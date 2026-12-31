//! Settings set tests; edit when that settings behavior changes.

use super::*;

#[test]
fn role_skill_selection_is_owned_validated_and_applies_on_next_read() {
    let dir = crate::testing::TempDir::new("settings", "role-skills");
    let mut file = file("\n[skills]\nrepo = \"example/skills\"\n");
    file.jobs.state = dir.path().to_path_buf();
    let (empty_store, _) = crate::store::testing::store();
    assert!(
        set(
            &file,
            &empty_store,
            "roles.flywheel.skills",
            Some("{}"),
            "flywheel",
            "w"
        )
        .is_err()
    );
    assert!(
        set(
            &super::file(""),
            &empty_store,
            "roles.flywheel.skills",
            Some("{}"),
            "flywheel",
            "w"
        )
        .is_err()
    );
    let path = dir.path().join("skills/example/skills");
    std::fs::create_dir_all(&path).unwrap();
    let index = crate::skills::Index {
        version: "v1".into(),
        skills: vec![crate::skills::Skill {
            name: "tdd".into(),
            description: "Tests".into(),
            size: 0,
            files: vec![],
        }],
        problems: vec![],
    };
    let state = crate::skills::State {
        index: Some(index),
        ..Default::default()
    };
    std::fs::write(path.join("pack.json"), serde_json::to_vec(&state).unwrap()).unwrap();
    let (store, _) = store();
    let key = "roles.flywheel.skills";
    let before = in_force(&file, &store).unwrap();
    assert!(
        set(
            &file,
            &store,
            key,
            Some("{ tdd = \"always\" }"),
            "switchyard",
            "w"
        )
        .is_err()
    );
    assert!(
        set(
            &file,
            &store,
            key,
            Some("{ missing = \"always\" }"),
            "flywheel",
            "w"
        )
        .is_err()
    );
    assert!(
        set(
            &file,
            &store,
            key,
            Some("{ tdd = \"sometimes\" }"),
            "flywheel",
            "w"
        )
        .is_err()
    );
    set(
        &file,
        &store,
        key,
        Some("{ tdd = \"always\" }"),
        "flywheel",
        "w",
    )
    .unwrap();
    assert!(before.role("flywheel").skills.is_none());
    let after = in_force(&file, &store).unwrap();
    assert_eq!(
        after.role("flywheel").skills.unwrap()["tdd"],
        crate::values::pipeline::SkillUse::Always
    );
    let rows = view(&file, &store).unwrap();
    let row = rows.iter().find(|row| row["key"] == key).unwrap();
    assert_eq!(row["value"], "{ tdd = \"always\" }");
    set(&file, &store, key, None, "flywheel", "w").unwrap();
    assert!(
        in_force(&file, &store)
            .unwrap()
            .role("flywheel")
            .skills
            .is_none()
    );

    let key = "pipeline.default.build.skills";
    assert!(
        set(
            &file,
            &store,
            key,
            Some("{ tdd = \"useful\" }"),
            "switchyard",
            "w"
        )
        .is_err()
    );
    let mut shared = file.clone();
    let mut other = shared.repos["example/widgets"].clone();
    other.role = Some("switchyard".into());
    shared.repos.insert("example/gadgets".into(), other);
    assert!(
        set(
            &shared,
            &store,
            key,
            Some("{ tdd = \"useful\" }"),
            "flywheel",
            "w"
        )
        .is_err()
    );
    set(
        &file,
        &store,
        key,
        Some("{ tdd = \"useful\" }"),
        "flywheel",
        "w",
    )
    .unwrap();
    set(&file, &store, key, None, "flywheel", "w").unwrap();
    let mut chief_file = file.clone();
    chief_file
        .roles
        .as_mut()
        .unwrap()
        .get_mut("surveyor")
        .unwrap()
        .chief = true;
    set(
        &chief_file,
        &store,
        "roles.flywheel.skills",
        Some("{ tdd = \"useful\" }"),
        "surveyor",
        "w",
    )
    .unwrap();
    set(
        &chief_file,
        &store,
        "roles.flywheel.skills",
        None,
        "surveyor",
        "w",
    )
    .unwrap();
    set(
        &chief_file,
        &store,
        key,
        Some("{ tdd = \"useful\" }"),
        "surveyor",
        "w",
    )
    .unwrap();
    set(&chief_file, &store, key, None, "surveyor", "w").unwrap();
    assert!(
        set(
            &file,
            &store,
            "pipeline.default.build.brief",
            Some("\"build\""),
            ADMIN,
            "w"
        )
        .is_err()
    );
    assert!(
        set(
            &file,
            &store,
            "pipeline.default.check.skills",
            Some("{}"),
            ADMIN,
            "w"
        )
        .is_err()
    );
    assert!(
        set(
            &file,
            &store,
            key,
            Some("{ missing = \"useful\" }"),
            ADMIN,
            "w"
        )
        .is_err()
    );
    let before = in_force(&file, &store).unwrap();
    set(&file, &store, key, Some("{ tdd = \"useful\" }"), ADMIN, "w").unwrap();
    let selected = |config: &Config| {
        config
            .pipelines
            .get("default")
            .unwrap()
            .nodes
            .iter()
            .find(|node| node.name == "build")
            .unwrap()
            .skills
            .clone()
    };
    assert!(selected(&before).is_none());
    assert_eq!(
        selected(&in_force(&file, &store).unwrap()).unwrap()["tdd"],
        crate::values::pipeline::SkillUse::Useful
    );
    let rows = view(&file, &store).unwrap();
    assert_eq!(
        rows.iter().find(|row| row["key"] == key).unwrap()["value"],
        "{ tdd = \"useful\" }"
    );
    set(&file, &store, key, None, ADMIN, "w").unwrap();
    assert!(selected(&in_force(&file, &store).unwrap()).is_none());

    let text = crate::config::testing::own_roles(
        &(crate::config::testing::grouped("yard.db") + "\n[skills]\nrepo = \"example/skills\"\n"),
    );
    let mut grouped = Config::parse(&text, Path::new("/srv/yard")).unwrap();
    grouped.jobs.state = dir.path().to_path_buf();
    let (other_store, _) = crate::store::testing::store();
    let unused = "pipeline.default.build.skills";
    for value in [Some("{ tdd = \"useful\" }"), None] {
        let why = refusal(set(
            &grouped,
            &other_store,
            unused,
            value,
            "switchyard",
            "w",
        ));
        assert!(why.contains("no repo uses default"), "{why}");
    }
    assert!(other_store.settings().unwrap().is_empty());
    let mut grouped_chief = grouped.clone();
    grouped_chief
        .roles
        .as_mut()
        .unwrap()
        .get_mut("surveyor")
        .unwrap()
        .chief = true;
    set(
        &grouped_chief,
        &other_store,
        unused,
        Some("{ tdd = \"useful\" }"),
        "surveyor",
        "w",
    )
    .unwrap();
    set(&grouped_chief, &other_store, unused, None, "surveyor", "w").unwrap();
    set(
        &grouped,
        &other_store,
        "pipeline.grouped.code_review.skills",
        Some("{ tdd = \"always\" }"),
        "flywheel",
        "w",
    )
    .unwrap();
    let now = in_force(&grouped, &other_store).unwrap();
    let pipeline = now.pipelines.get("grouped").unwrap();
    assert_eq!(
        pipeline
            .node("code_review")
            .unwrap()
            .skills
            .as_ref()
            .unwrap()["tdd"],
        crate::values::pipeline::SkillUse::Always
    );
    assert!(pipeline.node("build").unwrap().skills.is_none());
}

/// Values that are valid together stay so across a restart: a build on
/// family-b is checked against the review lists stored with it, not the
/// file's alone.
#[test]
fn at_start_values_valid_together_are_all_kept() {
    let (store, _) = store();
    let file = file(POOL);
    for key in ["models.review", "models.behaviour", "models.verify"] {
        set(&file, &store, key, Some("[\"claude-x\"]"), "flywheel", "w").unwrap();
    }
    set(
        &file,
        &store,
        "models.build",
        Some("[\"model-b\"]"),
        "flywheel",
        "w",
    )
    .unwrap();
    let config = at_start(&file, &store).unwrap();
    assert_eq!(config.models.build.get(Tier::Normal)[0].model, "model-b");
    assert_eq!(config.models.review.get(Tier::Normal)[0].model, "claude-x");
    assert!(
        store
            .setting_events()
            .unwrap()
            .iter()
            .all(|event| event.name != "setting.ignored")
    );
}

#[test]
fn a_value_admin_set_locks_its_tier_keys_and_its_parent_key() {
    let (first, _) = store();
    let file = file(POOL);
    set(
        &file,
        &first,
        "models.build",
        Some("[\"model-a\"]"),
        ADMIN,
        "owner",
    )
    .unwrap();
    let why = refusal(set(
        &file,
        &first,
        "models.build.normal",
        Some("[\"model-a\"]"),
        "flywheel",
        "w",
    ));
    assert!(why.contains("admin"), "{why}");
    let (other, _) = store();
    set(
        &file,
        &other,
        "models.build.normal",
        Some("[\"model-a\"]"),
        ADMIN,
        "owner",
    )
    .unwrap();
    let why = refusal(set(
        &file,
        &other,
        "models.build",
        Some("[\"model-a\"]"),
        "flywheel",
        "w",
    ));
    assert!(why.contains("admin"), "{why}");
    refusal(set(&file, &other, "models.build", None, "flywheel", "w"));
}

/// The example file with a `[console]` table.
#[test]
fn the_file_settings_hold_their_bounds_and_the_total_is_at_least_the_largest_file() {
    let bare = file("");
    let file = file(CONSOLE_TABLE);
    let cases: &[(&str, &[&str], &[&str])] = &[
        (
            "console.file_max_bytes",
            &["1024", "104857600"],
            &["1023", "104857601", "\"1024\""],
        ),
        (
            // At least the largest file, 10 MB by default; at most 10 GiB.
            "console.files_max_total_bytes",
            &["10000000", "10737418240"],
            &["9999999", "10737418241", "0"],
        ),
        (
            "console.file_kinds",
            &["[\"png\"]", "[\"text\", \"pdf\", \"markdown\"]"],
            &["[]", "[\"exe\"]", "[\"png\", \"png\"]", "\"png\"", "[3]"],
        ),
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
    // The largest file may not pass the total in force, set or the file's.
    let (store, _) = store();
    set(
        &file,
        &store,
        "console.files_max_total_bytes",
        Some("20000000"),
        "flywheel",
        "w",
    )
    .unwrap();
    let why = refusal(set(
        &file,
        &store,
        "console.file_max_bytes",
        Some("30000000"),
        "flywheel",
        "w",
    ));
    assert!(why.contains("below console.file_max_bytes"), "{why}");
    set(
        &file,
        &store,
        "console.file_max_bytes",
        Some("20000000"),
        "flywheel",
        "w",
    )
    .unwrap();
    set(
        &file,
        &store,
        "console.file_kinds",
        Some("[\"text\", \"png\"]"),
        "flywheel",
        "w",
    )
    .unwrap();
    let limits = file_limits(&file, &store);
    assert_eq!(
        (limits.max_bytes, limits.max_total),
        (20_000_000, 20_000_000)
    );
    assert_eq!(
        limits.kinds,
        [crate::store::FileKind::Text, crate::store::FileKind::Png]
            .into_iter()
            .collect()
    );
    // Each is listed, with its value and the file's.
    let rows = view(&file, &store).unwrap();
    let shown = |key: &str| rows.iter().find(|row| row["key"] == key).unwrap().clone();
    assert_eq!(shown("console.file_kinds")["value"], "[\"text\", \"png\"]");
    assert_eq!(shown("console.file_max_bytes")["file"], "10000000");
    let api = operating(&file, &store).unwrap();
    let kinds = api
        .iter()
        .find(|row| row["key"] == "console.file_kinds")
        .unwrap();
    assert_eq!(kinds["value"], json!(["text", "png"]));
    assert_eq!(kinds["default"].as_array().unwrap().len(), 11);
    assert_eq!(kinds["set_by"], "flywheel");
    assert!(
        kinds["bound"]
            .as_str()
            .unwrap()
            .starts_with("one or more of png")
    );
    // No [console] table: no console to set, and none listed.
    let (fresh, _) = crate::store::testing::store();
    let why = refusal(set(
        &bare,
        &fresh,
        "console.file_max_bytes",
        Some("2048"),
        "flywheel",
        "w",
    ));
    assert!(why.contains("no [console] table"), "{why}");
    assert!(
        !Key::all(&bare)
            .iter()
            .any(|key| key.name.starts_with("console."))
    );
}

#[test]
fn a_value_the_owner_set_is_held_from_a_role_and_shown_with_its_holder() {
    let (store, clock) = store();
    let file = file(CONSOLE_TABLE);
    let owner = crate::store::OWNER;
    set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("90"),
        owner,
        "the runners are slow",
    )
    .unwrap();
    let at = store.now();
    clock.advance(std::time::Duration::from_secs(600));
    for value in [Some("30"), None] {
        let why = refusal(set(
            &file,
            &store,
            "waits.ci_minutes",
            value,
            "flywheel",
            "w",
        ));
        let when = crate::store::cards::when_words(at, store.now());
        assert!(why.contains(&format!("set by owner at {when}")), "{why}");
    }
    // `yard settings` names the holder.
    let rows = view(&file, &store).unwrap();
    let line = text(&rows, store.now());
    let line = line
        .lines()
        .find(|l| l.starts_with("waits.ci_minutes = 90"))
        .unwrap();
    assert!(
        line.contains("set by owner at ") && line.contains("the runners are slow"),
        "{line}"
    );
    // Admin and the owner may change it; cleared, a role may set it.
    set(&file, &store, "waits.ci_minutes", Some("60"), ADMIN, "w").unwrap();
    set(&file, &store, "waits.ci_minutes", Some("45"), owner, "w").unwrap();
    set(&file, &store, "waits.ci_minutes", None, owner, "back").unwrap();
    set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("30"),
        "flywheel",
        "w",
    )
    .unwrap();
    assert_eq!(in_force(&file, &store).unwrap().waits.ci_minutes, 30);
    // The owner's hold covers the overlapping model keys, as admin's does.
    let file = file_with_pool();
    set(
        &file,
        &store,
        "models.review",
        Some("[\"claude-x\"]"),
        owner,
        "w",
    )
    .unwrap();
    let why = refusal(set(
        &file,
        &store,
        "models.review.deep",
        Some("[\"model-b\"]"),
        "flywheel",
        "w",
    ));
    assert!(
        why.contains("overlaps models.review, which was set by owner at"),
        "{why}"
    );
}

fn file_with_pool() -> Config {
    file(POOL)
}

#[test]
fn chief_can_change_its_own_setting() {
    let (store, _) = store();
    let mut file = file("");
    file.roles
        .as_mut()
        .unwrap()
        .get_mut("flywheel")
        .unwrap()
        .chief = true;
    set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("90"),
        "flywheel",
        "w",
    )
    .unwrap();
    set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("30"),
        "flywheel",
        "w",
    )
    .unwrap();
}

#[test]
fn chief_values_are_held_from_all_roles_and_preserve_events() {
    let (store, _) = store();
    let mut file = file("");
    file.roles
        .as_mut()
        .unwrap()
        .get_mut("flywheel")
        .unwrap()
        .chief = true;
    set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("90"),
        "flywheel",
        "w",
    )
    .unwrap();
    let rows = store.settings().unwrap();
    let events = store.setting_events().unwrap();
    for value in [Some("30"), None] {
        let why = refusal(set(
            &file,
            &store,
            "waits.ci_minutes",
            value,
            "another-role",
            "w",
        ));
        assert!(why.contains("set by flywheel"), "{why}");
        assert_eq!(store.settings().unwrap(), rows);
        assert_eq!(store.setting_events().unwrap(), events);
    }
    set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("30"),
        "flywheel",
        "w",
    )
    .unwrap();
    assert_eq!(store.settings().unwrap()[0].by, "flywheel");
    let rows = store.settings().unwrap();
    let events = store.setting_events().unwrap();
    for value in [Some("45"), None] {
        let why = refusal(set(
            &file,
            &store,
            "waits.ci_minutes",
            value,
            "another-role",
            "w",
        ));
        assert!(why.contains("set by flywheel"), "{why}");
        assert_eq!(store.settings().unwrap(), rows);
        assert_eq!(store.setting_events().unwrap(), events);
    }
    set(&file, &store, "waits.ci_minutes", None, "flywheel", "w").unwrap();
    assert!(store.settings().unwrap().is_empty());
    assert_eq!(store.setting_events().unwrap().len(), events.len() + 1);
    set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("30"),
        "another-role",
        "w",
    )
    .unwrap();
}

#[test]
fn chief_model_overlap_respects_each_holder() {
    let mut file = file_with_pool();
    file.roles
        .as_mut()
        .unwrap()
        .get_mut("flywheel")
        .unwrap()
        .chief = true;
    for holder in [ADMIN, crate::store::OWNER] {
        for (held, requested) in [
            ("models.review", "models.review"),
            ("models.review", "models.review.deep"),
            ("models.review.deep", "models.review"),
        ] {
            let (store, _) = store();
            set(&file, &store, held, Some("[\"claude-x\"]"), holder, "w").unwrap();
            for value in [Some("[\"model-b\"]"), None] {
                let why = refusal(set(&file, &store, requested, value, "flywheel", "w"));
                assert!(why.contains(&format!("set by {holder}")), "{why}");
            }
        }
        // A chief row sorted before the protected row must not mask it.
        let (store, _) = store();
        set(
            &file,
            &store,
            "models.review",
            Some("[\"claude-x\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
        set(
            &file,
            &store,
            "models.review.deep",
            Some("[\"model-b\"]"),
            holder,
            "w",
        )
        .unwrap();
        let why = refusal(set(
            &file,
            &store,
            "models.review",
            Some("[\"model-b\"]"),
            "flywheel",
            "w",
        ));
        assert!(why.contains(&format!("set by {holder}")), "{why}");
    }
    for (held, requested) in [
        ("models.review", "models.review.deep"),
        ("models.review.deep", "models.review"),
    ] {
        let (store, _) = store();
        set(&file, &store, held, Some("[\"claude-x\"]"), "flywheel", "w").unwrap();
        set(
            &file,
            &store,
            requested,
            Some("[\"model-b\"]"),
            "flywheel",
            "w",
        )
        .unwrap();
    }
}

#[test]
fn a_value_admin_set_is_refused_to_a_role() {
    let (store, _) = store();
    let file = file("");
    set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("90"),
        ADMIN,
        "owner's call",
    )
    .unwrap();
    let why = refusal(set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("30"),
        "flywheel",
        "w",
    ));
    assert!(why.contains("set by admin"), "{why}");
    refusal(set(
        &file,
        &store,
        "waits.ci_minutes",
        None,
        "flywheel",
        "w",
    ));
    set(&file, &store, "waits.ci_minutes", Some("30"), ADMIN, "w").unwrap();
    assert_eq!(in_force(&file, &store).unwrap().waits.ci_minutes, 30);
}

#[test]
fn at_start_a_value_the_file_no_longer_allows_is_ignored_once() {
    let (store, _) = store();
    let before = file(POOL);
    set(
        &before,
        &store,
        "models.review",
        Some("[\"claude-x\"]"),
        "flywheel",
        "w",
    )
    .unwrap();
    set(
        &before,
        &store,
        "waits.ci_minutes",
        Some("90"),
        "flywheel",
        "w",
    )
    .unwrap();
    // The file drops the pool.
    let after = file("");
    let config = at_start(&after, &store).unwrap();
    assert_eq!(config.models.review, after.models.review);
    assert_eq!(config.waits.ci_minutes, 90);
    let ignored: Vec<_> = store
        .setting_events()
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "setting.ignored")
        .collect();
    assert_eq!(ignored.len(), 1);
    assert_eq!(ignored[0].payload["key"], "models.review");
    assert!(
        ignored[0].payload["reason"]
            .as_str()
            .unwrap()
            .contains("\"claude-x\" is not in the file")
    );
    // Not used, and shown so.
    assert_eq!(
        in_force(&after, &store).unwrap().models.review,
        after.models.review
    );
    let rows = view(&after, &store).unwrap();
    let row = rows
        .iter()
        .find(|row| row["key"] == "models.review")
        .unwrap();
    assert!(row["set"]["ignored"].is_string());
    assert!(
        text(&rows, store.now()).contains("models.review = [\"model-b\"]\tignored: [\"claude-x\"]")
    );
    // A second start appends nothing more; a file that allows it again
    // uses it again.
    at_start(&after, &store).unwrap();
    assert_eq!(store.setting_events().unwrap().len(), 3);
    let config = at_start(&before, &store).unwrap();
    assert_eq!(config.models.review.get(Tier::Normal)[0].model, "claude-x");
    assert_eq!(store.settings().unwrap()[0].ignored, None);
}

#[test]
fn at_start_values_of_a_table_that_fail_together_are_ignored_together() {
    let (store, _) = store();
    let file = file(POOL);
    // Each loads alone; together the build is on review's family.
    set(
        &file,
        &store,
        "models.review",
        Some("[\"claude-x\"]"),
        "flywheel",
        "w",
    )
    .unwrap();
    let both = set(
        &file,
        &store,
        "models.build",
        Some("[\"model-b\"]"),
        "flywheel",
        "w",
    );
    assert!(both.is_err());
    store
        .set_setting(
            "models.build",
            Some("[\"model-b\"]"),
            "flywheel",
            "w",
            |_| Ok(()),
        )
        .unwrap();
    store
        .set_setting("models.review", None, "flywheel", "w", |_| Ok(()))
        .unwrap();
    store
        .set_setting(
            "models.review",
            Some("[\"model-a\"]"),
            "flywheel",
            "w",
            |_| Ok(()),
        )
        .unwrap();
    store
        .set_setting("waits.ci_minutes", Some("90"), "flywheel", "w", |_| Ok(()))
        .unwrap();
    let config = at_start(&file, &store).unwrap();
    assert_eq!(config.models, file.models);
    assert_eq!(config.waits.ci_minutes, 90);
    let ignored: Vec<String> = store
        .settings()
        .unwrap()
        .into_iter()
        .filter(|row| row.ignored.is_some())
        .map(|row| row.key)
        .collect();
    assert_eq!(ignored, ["models.build", "models.review"]);
}
