//! Settings view tests; edit when that settings behavior changes.

use super::*;

const NO_CONTROL: [&str; 13] = [
    "share_milestones",
    "pr_title",
    "commit_message",
    "pull_requests.labels",
    "pull_requests.draft",
    "pull_requests.draft_checks",
    "merge_skip_repeat",
    "split_lines",
    "merge_method",
    "close_issue",
    "file_flake_tickets",
    "alert_workflows",
    "deep_paths",
];

/// The keys of settings.md's operating table, each of its rows' first
/// cell, with `<step>` and `<name>` filled in from `file`.
fn table_keys(file: &Config) -> BTreeSet<String> {
    let doc = include_str!("../../../docs/design/settings.md");
    let table = doc
        .split("Operating settings, the whole list:")
        .nth(1)
        .expect("the operating table");
    let rows = table
        .lines()
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .skip(2);
    let mut keys = BTreeSet::new();
    for row in rows {
        let cell = row.split('|').nth(1).unwrap_or_default();
        for key in cell.split('`').skip(1).step_by(2) {
            match key {
                "models.<step>" => keys.extend(STEPS.map(|step| format!("models.{step}"))),
                "roles.<name>.model" => {
                    keys.extend(
                        file.roles
                            .iter()
                            .flatten()
                            .map(|(role, _)| format!("roles.{role}.model")),
                    );
                }
                "roles.<name>.skills" if file.skills.is_some() => {
                    keys.extend(
                        file.roles
                            .iter()
                            .flatten()
                            .map(|(role, _)| format!("roles.{role}.skills")),
                    );
                }
                "pipeline.<name>.<node>.skills" if file.skills.is_some() => {
                    keys.extend(
                        Key::all(file)
                            .into_iter()
                            .filter(|key| key.name.starts_with("pipeline."))
                            .map(|key| key.name),
                    );
                }
                "roles.<name>.skills" | "pipeline.<name>.<node>.skills" => {}
                key if key.starts_with("repos.<name>.") => {
                    let field = key.strip_prefix("repos.<name>.").unwrap();
                    keys.extend(
                        file.repos
                            .keys()
                            .map(|repo| format!("repos.{repo}.{field}")),
                    );
                }
                key => {
                    keys.insert(key.to_string());
                }
            }
        }
    }
    keys
}

/// Every key of settings.md's operating table has a row in the read with
/// the control and the `min` and `max` of its bound; the read lists no
/// key the table lacks, with or without a `[console]` table.
#[test]
fn every_operating_key_names_its_input_with_its_bound() {
    let model = "{ model = \"model-a\", family = \"family-a\", display = \"Model A\" }";
    let text = format!("{POOL}\n[roles.flywheel]\nmodel = {model}\n");
    let with = file(&format!("{text}\n[console]\nlisten = \"127.0.0.1:7878\"\n"));
    let without = file(&text);
    let int = |min: i64, max: Option<i64>, unit: &str| json!({"kind": "int", "min": min, "max": max, "unit": unit});
    let roles: Vec<&str> = with.role_names();
    let one_role = json!({"kind": "role", "choices": roles});
    let many_roles = json!({"kind": "role", "choices": roles, "many": true});
    let mut want: Vec<(&str, Value)> = vec![
        ("jobs.job_timeout_secs", int(60, Some(86_400), "seconds")),
        ("jobs.check_timeout_secs", int(60, Some(86_400), "seconds")),
        ("waits.alert_after_minutes", int(1, None, "minutes")),
        ("waits.ci_minutes", int(1, None, "minutes")),
        ("parks.absent_minutes", int(1, None, "minutes")),
        ("service.host_alert_secs", int(1, None, "seconds")),
        (
            "service.lane_wait_move_secs",
            json!({"kind": "int", "min": 300, "max": 86_400, "unit": "seconds", "off": true}),
        ),
        ("service.pages", Value::Null),
        ("limits.pass_errors", int(1, Some(20), "count")),
        ("limits.no_progress", int(2, Some(20), "count")),
        ("limits.merge_refusals", int(1, Some(50), "count")),
        ("limits.spend_factor", int(1, Some(20), "count")),
        ("limits.saved_work_days", int(1, None, "days")),
        ("limits.git_timeout_secs", int(30, Some(7200), "seconds")),
        ("limits.github_timeout_secs", int(5, Some(300), "seconds")),
        ("console.stuck_minutes", int(5, None, "minutes")),
        ("console.silent_minutes", int(10, Some(1440), "minutes")),
        ("console.yardd_replies_to", one_role),
        ("console.workflow_diff_max_lines", int(20, None, "count")),
        ("alerts.owner_after_minutes", int(1, None, "minutes")),
        ("alerts.present_minutes", int(1, None, "minutes")),
        ("merge_lock_lease_secs", int(60, Some(600), "seconds")),
        ("store.wait_days", int(1, Some(90), "days")),
        ("store.github_call_days", int(1, None, "days")),
        ("started_limit", int(1, None, "count")),
        ("dispatch_stop_after", int(2, Some(50), "count")),
        (
            "console.file_max_bytes",
            json!({"kind": "bytes", "min": KIB, "max": 100 * MIB}),
        ),
        (
            "console.files_max_total_bytes",
            json!({"kind": "bytes", "min": with.file_limits().max_bytes, "max": 10 * GIB}),
        ),
    ];
    for alert in [
        "alerts.host",
        "alerts.github_repo",
        "alerts.ci_queued",
        "alerts.activation_failed",
        "alerts.token_cap",
        "alerts.yardd",
    ] {
        want.push((alert, many_roles.clone()));
    }
    let repos: Vec<String> = with
        .repos
        .keys()
        .map(|repo| format!("repos.{repo}.ci_start_minutes"))
        .collect();
    assert!(!repos.is_empty());
    for name in &repos {
        want.push((name, int(1, None, "minutes")));
    }
    let fixes: Vec<String> = with
        .repos
        .keys()
        .map(|repo| format!("repos.{repo}.fix_cancel_after_secs"))
        .collect();
    for name in &fixes {
        want.push((name, int(1, None, "seconds")));
    }
    let limits: Vec<String> = with
        .repos
        .keys()
        .map(|repo| format!("repos.{repo}.open_pr_limit"))
        .collect();
    for name in &limits {
        want.push((name, int(1, None, "count")));
    }
    let shares: Vec<String> = with
        .repos
        .keys()
        .map(|repo| format!("repos.{repo}.share_percent"))
        .collect();
    for name in &shares {
        want.push((name, int(0, Some(90), "percent")));
    }
    let waits: Vec<String> = with
        .repos
        .keys()
        .map(|repo| format!("repos.{repo}.overlap_wait_minutes"))
        .collect();
    for name in &waits {
        want.push((name, int(0, None, "minutes")));
    }
    let groups: Vec<String> = with
        .repos
        .keys()
        .map(|repo| format!("repos.{repo}.failure_group_hours"))
        .collect();
    for name in &groups {
        want.push((name, int(0, None, "hours")));
    }
    // A list of milestone names, a subject template and a switch have no control:
    // `yard set` changes them.
    let names: Vec<String> = with
        .repos
        .keys()
        .flat_map(|repo| NO_CONTROL.map(|field| format!("repos.{repo}.{field}")))
        .collect();
    for name in &names {
        want.push((name, Value::Null));
    }
    let kinds = "console.file_kinds";

    for file in [&with, &without] {
        let (store, _) = store();
        let rows = operating(file, &store).unwrap();
        let input = |name: &str| {
            rows.iter()
                .find(|row| row["key"] == name)
                .unwrap_or_else(|| panic!("{name} is not in the read"))["input"]
                .clone()
        };
        // The table's keys, each with its input.
        let table = table_keys(file);
        for name in table
            .iter()
            .filter(|name| !names.contains(name) && *name != "service.pages")
        {
            assert!(input(name)["kind"].is_string(), "{name}");
        }
        for (name, expected) in &want {
            assert!(
                table.contains(*name),
                "{name} is not in settings.md's table"
            );
            assert_eq!(input(name), *expected, "{name}");
        }
        // Every other key of the table is a model list, a role's model or
        // the file kinds.
        for name in &table {
            if want.iter().all(|(key, _)| key != name) {
                let kind = input(name)["kind"].clone();
                let expected = match name.as_str() {
                    key if key == kinds => "kinds",
                    key if key.starts_with("roles.") => "model",
                    key if key.starts_with("models.") => "models",
                    key => panic!("{key} has no expected input"),
                };
                assert_eq!(kind, expected, "{name}");
            }
        }
        // And the read lists nothing the table lacks.
        for row in &rows {
            let name = row["key"].as_str().unwrap();
            assert!(
                table.contains(name) || name.starts_with("models."),
                "{name} is read but not in settings.md's table"
            );
            let has_input = row["input"]["kind"].is_string()
                || name.ends_with(".share_milestones")
                || name == "service.pages";
            assert!(has_input || names.iter().any(|n| n == name), "{name}");
        }
    }
    let file = &with;
    let kinds = Key::of(file, kinds).unwrap().input(file, file);
    assert_eq!(kinds["choices"].as_array().unwrap().len(), 11);
    // The pool first, then each other name the lists give, each once,
    // with its display name or else its name.
    let choices = Key::of(file, "models.fix").unwrap().input(file, file);
    assert_eq!(choices["kind"], "models");
    let names: Vec<&str> = choices["choices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|choice| choice["name"].as_str().unwrap())
        .collect();
    assert_eq!(names[..3], ["model-b", "claude-x", "model-a"]);
    assert!(names.contains(&"model-a-large"), "{names:?}");
    let mut seen = BTreeSet::new();
    assert!(names.iter().all(|name| seen.insert(*name)), "{names:?}");
    assert_eq!(
        choices["choices"][1],
        json!({"name": "claude-x", "display": "claude-x", "family": "family-c"})
    );
    let model = Key::of(file, "roles.flywheel.model")
        .unwrap()
        .input(file, file);
    assert_eq!(model["kind"], "model");
    assert_eq!(model["choices"], choices["choices"]);
    // Every key the read lists has one.
    // A list of milestone names and a subject template have no control:
    // `yard set` changes them.
    let no_control = NO_CONTROL;
    for key in Key::all(file) {
        let input = key.input(file, file);
        let has_input =
            input["kind"].is_string() || no_control.iter().any(|field| key.name.ends_with(field));
        assert!(
            has_input || names.contains(&key.name.as_str()) || key.name == "service.pages",
            "{}: {input}",
            key.name
        );
    }
}

/// The total's least follows the largest file in force, so the control
/// never offers a total the set refuses.
#[test]
fn the_total_files_input_starts_at_the_largest_file_in_force() {
    let (store, _) = store();
    let file = file("\n[console]\nlisten = \"127.0.0.1:7878\"\n");
    set(
        &file,
        &store,
        "console.file_max_bytes",
        Some("50000000"),
        ADMIN,
        "w",
    )
    .unwrap();
    let rows = operating(&file, &store).unwrap();
    let total = rows
        .iter()
        .find(|row| row["key"] == "console.files_max_total_bytes")
        .unwrap();
    assert_eq!(total["input"]["min"], 50_000_000);
    let no_control = NO_CONTROL;
    assert!(rows.iter().all(|row| {
        let key = row["key"].as_str().unwrap();
        key == "service.pages"
            || row["input"]["kind"].is_string()
            || no_control.iter().any(|end| key.ends_with(end))
    }));
}

/// The nine keys settings.md lists that `yard set` did not take: each
/// holds its bound at both edges, is refused one past, shows the value
/// in force, and shows its default when the file has no `[console]`.
#[test]
fn the_keys_settings_md_lists_are_set_within_their_bounds_and_shown() {
    let file = file(CONSOLE_TABLE);
    let cases: &[(&str, &[&str], &[&str], &str)] = &[
        (
            "limits.saved_work_days",
            &["1", "30", "3650"],
            &["0", "-1", "\"30\""],
            "30",
        ),
        (
            "limits.git_timeout_secs",
            &["30", "7200"],
            &["29", "7201"],
            "600",
        ),
        (
            "limits.github_timeout_secs",
            &["5", "300"],
            &["4", "301"],
            "30",
        ),
        (
            "console.silent_minutes",
            &["10", "1440"],
            &["9", "1441"],
            "120",
        ),
        (
            "console.workflow_diff_max_lines",
            &["20", "5000"],
            &["19", "0"],
            "200",
        ),
        (
            "merge_lock_lease_secs",
            &["60", "600"],
            &["59", "601"],
            "60",
        ),
        (
            "service.lane_wait_move_secs",
            &["0", "300", "86400"],
            &["1", "299", "86401", "-1"],
            "1800",
        ),
        ("service.pages", &["true", "false"], &["0"], "true"),
        (
            "console.yardd_replies_to",
            &["\"flywheel\"", "\"surveyor\""],
            &["\"nobody\"", "[\"flywheel\"]", "3"],
            // The role `[tickets] unknown_filer` names.
            "\"surveyor\"",
        ),
    ];
    for (key, taken, refused, default) in cases {
        let (first, _) = store();
        let config = in_force(&file, &first).unwrap();
        let shown_key = Key::of(&file, key).unwrap();
        assert_eq!(shown(&config, &shown_key), *default, "{key}");
        for value in *taken {
            let (store, _) = store();
            set(&file, &store, key, Some(value), ADMIN, "w")
                .unwrap_or_else(|error| panic!("{key} = {value}: {error}"));
            let config = in_force(&file, &store).unwrap();
            assert_eq!(shown(&config, &shown_key), *value, "{key}");
        }
        for value in *refused {
            let (store, _) = store();
            let why = refusal(set(&file, &store, key, Some(value), ADMIN, "w"));
            assert!(why.contains(key), "{key} = {value}: {why}");
            assert!(store.settings().unwrap().is_empty());
        }
    }
    // The value in force is what the config holds, not only what is shown.
    let (forced, _) = store();
    for (key, value) in [
        ("limits.git_timeout_secs", "90"),
        ("limits.github_timeout_secs", "12"),
        ("limits.saved_work_days", "45"),
        ("console.silent_minutes", "240"),
        ("console.workflow_diff_max_lines", "80"),
        ("console.yardd_replies_to", "\"flywheel\""),
        ("merge_lock_lease_secs", "120"),
        ("service.lane_wait_move_secs", "0"),
    ] {
        set(&file, &forced, key, Some(value), ADMIN, "w").unwrap();
    }
    let now = in_force(&file, &forced).unwrap();
    assert_eq!(now.limits.git_timeout_secs, 90);
    assert_eq!(now.limits.github_timeout_secs, 12);
    assert_eq!(now.limits.saved_work_days, 45);
    assert_eq!(now.silent_minutes(), 240);
    assert_eq!(
        now.console.as_ref().map(|c| c.workflow_diff_max_lines),
        Some(80)
    );
    assert_eq!(
        now.console
            .as_ref()
            .and_then(|c| c.yardd_replies_to.as_deref()),
        Some("flywheel")
    );
    assert_eq!(now.merge_lock_lease_secs, 120);
    assert_eq!(now.service.lane_wait_move_secs, 0);
    // A bound the file's own value must hold at load, as a set one does.
    let text = |extra: &str| crate::config::testing::full("yard.db") + extra;
    for bad in [
        "\n[service]\nlane_wait_move_secs = 299\n",
        "\n[limits]\ngit_timeout_secs = 29\n",
        "\n[limits]\ngithub_timeout_secs = 301\n",
    ] {
        assert!(
            Config::parse(&text(bad), Path::new("/srv/yard")).is_err(),
            "{bad}"
        );
    }
    // With no `[console]` table the console keys show their defaults and
    // are not set.
    let bare = self::file("");
    let (bare_store, _) = store();
    let rows = operating(&bare, &bare_store).unwrap();
    for (key, _, _, default) in cases.iter().filter(|case| case.0.starts_with("console.")) {
        let row = rows.iter().find(|row| row["key"] == *key).unwrap();
        assert_eq!(
            row["value"],
            serde_json::to_value(parse_value(default).unwrap()).unwrap(),
            "{key}"
        );
        assert!(row["input"]["kind"].is_string(), "{key}");
        let why = refusal(set(&bare, &bare_store, key, Some(default), ADMIN, "w"));
        assert!(why.contains("no [console] table"), "{key}: {why}");
    }
}

/// A file's per-file maximum is at most the total in force, so the control
/// never offers a size the set refuses (a 1 MiB total, 2 MiB file).
#[test]
fn the_file_max_input_stops_at_the_total_in_force() {
    let (store, _) = store();
    let file = file(CONSOLE_TABLE);
    let max_of = |store: &Store| {
        let rows = operating(&file, store).unwrap();
        let row = rows
            .iter()
            .find(|row| row["key"] == "console.file_max_bytes")
            .unwrap();
        (row["input"]["min"].clone(), row["input"]["max"].clone())
    };
    assert_eq!(max_of(&store), (json!(KIB), json!(100 * MIB)));
    set(
        &file,
        &store,
        "console.file_max_bytes",
        Some("1048576"),
        ADMIN,
        "w",
    )
    .unwrap();
    set(
        &file,
        &store,
        "console.files_max_total_bytes",
        Some("1048576"),
        ADMIN,
        "w",
    )
    .unwrap();
    assert_eq!(max_of(&store), (json!(KIB), json!(MIB)));
    // The offered edge is taken; one past it is what the old input offered.
    set(
        &file,
        &store,
        "console.file_max_bytes",
        Some("1048576"),
        ADMIN,
        "w",
    )
    .unwrap();
    let why = refusal(set(
        &file,
        &store,
        "console.file_max_bytes",
        Some("2097152"),
        ADMIN,
        "w",
    ));
    assert!(why.contains("console.files_max_total_bytes"), "{why}");
    // A total above 100 MiB leaves the 100 MiB cap.
    set(
        &file,
        &store,
        "console.files_max_total_bytes",
        Some("1073741824"),
        ADMIN,
        "w",
    )
    .unwrap();
    assert_eq!(max_of(&store), (json!(KIB), json!(100 * MIB)));
}

/// The `family` an input gives, held as the app holds it.
fn family_allows(rule: &Value, list: &[String]) -> bool {
    let families = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_str().unwrap().to_string())
            .collect()
    };
    let mut authors = families(&rule["authors"]);
    match rule["as"].as_str().unwrap() {
        "author" => {
            authors.extend(list.iter().cloned());
            rule["reviews"]
                .as_array()
                .unwrap()
                .iter()
                .all(|review| families(review).iter().any(|f| !authors.contains(f)))
        }
        _ => list.iter().any(|f| !authors.contains(f)),
    }
}

/// A list whose families the input's `family` allows is accepted, and one
/// it does not is refused by the set, for every author and reviewer key.
#[test]
fn the_family_an_input_gives_agrees_with_what_the_set_accepts() {
    let file = file(POOL);
    let (first, _) = store();
    let config = in_force(&file, &first).unwrap();
    let family_of = |name: &str| {
        pool(&file)
            .into_iter()
            .find(|entry| entry.model == name)
            .unwrap()
            .family
    };
    let lists: &[&[&str]] = &[
        &["model-a"],
        &["model-b"],
        &["claude-x"],
        &["model-a", "model-b"],
        &["model-b", "claude-x"],
        &["model-a", "claude-x"],
    ];
    let mut refused = 0;
    for step in ["build", "fix", "review", "behaviour", "verify"] {
        for tier in [None, Some("small"), Some("deep")] {
            let key = match tier {
                Some(tier) => format!("models.{step}.{tier}"),
                None => format!("models.{step}"),
            };
            let input = Key::of(&file, &key).unwrap().input(&file, &config);
            let rule = &input["family"];
            assert!(rule.is_object(), "{key}: {input}");
            for list in lists {
                let families: Vec<String> = list.iter().map(|name| family_of(name)).collect();
                let text = format!(
                    "[{}]",
                    list.iter()
                        .map(|name| format!("\"{name}\""))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let (store, _) = store();
                let result = set(&file, &store, &key, Some(&text), "flywheel", "w");
                let allowed = family_allows(rule, &families);
                assert_eq!(
                    result.is_ok(),
                    allowed,
                    "{key} = {text}: allowed {allowed}, set {result:?}; rule {rule}"
                );
                refused += usize::from(!allowed);
            }
        }
    }
    assert!(refused > 10, "the lists exercise the rule: {refused}");
    // A step the rule does not name, and a role's model, carry none.
    for key in ["models.diagnose", "models.questions"] {
        let input = Key::of(&file, key).unwrap().input(&file, &config);
        assert!(input.get("family").is_none(), "{key}: {input}");
    }
}

/// Under `prefer_different` no list is barred by its family, so no
/// input gives one, and the set accepts a list of the authors' alone.
#[test]
fn under_prefer_different_no_input_gives_a_family() {
    let text = crate::config::testing::full("yard.db").replacen(
        "\n[models]\n",
        "\n[models]\nreview_family = \"prefer_different\"\n",
        1,
    ) + POOL;
    let file = Config::parse(&text, Path::new("/srv/yard")).unwrap();
    assert_eq!(
        file.models.review_family,
        crate::config::ReviewFamily::PreferDifferent
    );
    let (first, _) = store();
    let config = in_force(&file, &first).unwrap();
    for key in ["models.build", "models.review", "models.verify.deep"] {
        let input = Key::of(&file, key).unwrap().input(&file, &config);
        assert!(input.get("family").is_none(), "{key}: {input}");
    }
    let (store, _) = store();
    let list = Some("[\"model-a\"]");
    set(&file, &store, "models.review", list, "flywheel", "w").unwrap();
}

/// `model`'s "None": `[]` takes the role's model away, and a clear puts
/// the file's back.
#[test]
fn a_role_model_set_to_none_leaves_the_role_with_none() {
    let (store, _) = store();
    let file = file("\n[roles.flywheel]\nmodel = { model = \"model-a\", family = \"family-a\" }\n");
    set(
        &file,
        &store,
        "roles.flywheel.model",
        Some("[]"),
        ADMIN,
        "w",
    )
    .unwrap();
    let now = in_force(&file, &store).unwrap();
    assert_eq!(now.role("flywheel").model, None);
    let key = Key::of(&file, "roles.flywheel.model").unwrap();
    assert_eq!(shown(&now, &key), "none");
    // A step's list may not be empty.
    let why = refusal(set(&file, &store, "models.fix", Some("[]"), ADMIN, "w"));
    assert!(why.contains("is a list of model names"), "{why}");
    set(&file, &store, "roles.flywheel.model", None, ADMIN, "w").unwrap();
    let now = in_force(&file, &store).unwrap();
    assert_eq!(shown(&now, &key), "[\"model-a\"]");
}
