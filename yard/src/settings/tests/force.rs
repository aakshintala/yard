//! Settings force tests; edit when that settings behavior changes.

use super::*;
use crate::StoreConfig;

#[test]
fn a_set_value_is_in_force_and_a_clear_puts_the_files_back() {
    let (store, _) = store();
    let file = file("");
    set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("90"),
        "switchyard",
        "slow CI",
    )
    .unwrap();
    set(
        &file,
        &store,
        "store.wait_days",
        Some("30"),
        "flywheel",
        "disk",
    )
    .unwrap();
    set(
        &file,
        &store,
        "alerts.host",
        Some("\"flywheel\""),
        "flywheel",
        "w",
    )
    .unwrap();
    set(
        &file,
        &store,
        "jobs.job_timeout_secs",
        Some("7200"),
        "flywheel",
        "w",
    )
    .unwrap();
    let config = in_force(&file, &store).unwrap();
    assert_eq!(config.waits.ci_minutes, 90);
    assert_eq!(config.store.wait_days, 30);
    assert_eq!(config.alerts.host, "flywheel");
    assert_eq!(config.jobs.job_timeout_secs, 7200);
    assert_eq!(config.database, file.database);
    let rows = view(&file, &store).unwrap();
    let row = rows
        .iter()
        .find(|row| row["key"] == "waits.ci_minutes")
        .unwrap();
    assert_eq!(row["value"], "90");
    assert_eq!(row["file"], file.waits.ci_minutes.to_string());
    assert_eq!(row["set"]["by"], "switchyard");
    assert_eq!(row["set"]["why"], "slow CI");
    let shown = text(&rows, store.now());
    assert!(
        shown.contains("waits.ci_minutes = 90\t(file: 60; set by switchyard"),
        "{shown}"
    );
    assert!(shown.contains("models.fix = "), "{shown}");
    assert!(shown.contains("alerts.present_minutes = 20"), "{shown}");
    set(&file, &store, "waits.ci_minutes", None, "flywheel", "green").unwrap();
    assert_eq!(
        in_force(&file, &store).unwrap().waits.ci_minutes,
        file.waits.ci_minutes
    );
    let why = refusal(set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("5"),
        "flywheel",
        " ",
    ));
    assert!(why.contains("--why"), "{why}");
    let long = "x".repeat(WHY_MAX + 1);
    refusal(set(
        &file,
        &store,
        "waits.ci_minutes",
        Some("5"),
        "flywheel",
        &long,
    ));
}

/// `store.github_call_days` is an operating setting (settings.md): set,
/// shown with the file's value, and cleared back to it (D21).
#[test]
fn store_github_call_days_is_set_shown_and_cleared() {
    let (store, _) = store();
    let file = file("");
    let row = |store: &Store| {
        view(&file, store)
            .unwrap()
            .into_iter()
            .find(|row| row["key"] == "store.github_call_days")
            .expect("the key is shown")
    };
    assert_eq!(row(&store)["value"], "30");
    set(
        &file,
        &store,
        "store.github_call_days",
        Some("7"),
        "flywheel",
        "disk",
    )
    .unwrap();
    assert_eq!(in_force(&file, &store).unwrap().store.github_call_days, 7);
    let shown = row(&store);
    assert_eq!(shown["value"], "7");
    assert_eq!(shown["file"], "30");
    set(
        &file,
        &store,
        "store.github_call_days",
        None,
        "flywheel",
        "done",
    )
    .unwrap();
    assert_eq!(in_force(&file, &store).unwrap().store.github_call_days, 30);
    assert_eq!(row(&store)["value"], "30");
}

/// The pass that started a job keeps the config it started with; the
/// next pass reads the store again and its job takes the new list.
#[test]
fn the_next_job_takes_a_set_model_list_and_a_running_job_keeps_its_own() {
    let (store, _) = store();
    let file = file(POOL);
    let running = in_force(&file, &store).unwrap();
    assert_eq!(names(&running, JobKind::Fix, Tier::Normal), ["model-a"]);
    let event = set(
        &file,
        &store,
        "models.fix",
        Some("[\"model-a-large\", \"model-a\"]"),
        "flywheel",
        "claude weekly at 9%",
    )
    .unwrap();
    assert_eq!(
        event.payload,
        json!({"key": "models.fix", "from": null, "to": "[\"model-a-large\", \"model-a\"]",
               "by": "flywheel", "why": "claude weekly at 9%", "decision": null})
    );
    let next = in_force(&file, &store).unwrap();
    assert_eq!(
        names(&next, JobKind::Fix, Tier::Normal),
        ["model-a-large", "model-a"]
    );
    assert_eq!(names(&running, JobKind::Fix, Tier::Normal), ["model-a"]);
    let cleared = set(&file, &store, "models.fix", None, "flywheel", "quota reset").unwrap();
    assert_eq!(cleared.payload["from"], "[\"model-a-large\", \"model-a\"]");
    assert_eq!(cleared.payload["to"], Value::Null);
    assert_eq!(
        names(
            &in_force(&file, &store).unwrap(),
            JobKind::Fix,
            Tier::Normal
        ),
        ["model-a"]
    );
}

#[test]
fn a_failed_read_of_the_settings_keeps_the_last_read_in_force() {
    let (store, _) = store();
    let file = file(POOL);
    set(
        &file,
        &store,
        "jobs.job_timeout_secs",
        Some("7200"),
        "flywheel",
        "w",
    )
    .unwrap();
    in_force(&file, &store).unwrap();
    crate::store::testing::break_settings(&store);
    let kept = in_force(&file, &store).unwrap();
    assert_eq!(kept.jobs.job_timeout_secs, 7200);
}

#[test]
fn two_stores_on_one_database_share_one_build_of_the_merged_config() {
    use crate::dispatcher::counts;
    let dir = crate::testing::TempDir::new("settings", "shared-build");
    let mut file = file(POOL);
    file.database = dir.path().join("yard.db");
    let clock = Arc::new(crate::ports::clock::SystemClock);
    let one = Store::open(&file.database, clock.clone()).unwrap();
    let two = Store::open(&file.database, clock).unwrap();
    set(
        &file,
        &one,
        "jobs.job_timeout_secs",
        Some("7200"),
        "flywheel",
        "w",
    )
    .unwrap();

    let before = counts::now().configs_built;
    for store in [&one, &two] {
        assert_eq!(in_force(&file, store).unwrap().jobs.job_timeout_secs, 7200);
    }
    assert_eq!(counts::now().configs_built - before, 1);
}

#[test]
fn a_failed_read_with_no_read_before_it_reaches_the_caller() {
    let (store, _) = store();
    let file = file(POOL);
    crate::store::testing::break_settings(&store);
    assert!(in_force(&file, &store).is_err());
}

#[test]
fn a_stored_value_whose_key_the_file_lost_is_listed_with_its_reason() {
    let (store, _) = store();
    let with = file("");
    let repo = with.repos.keys().next().unwrap().clone();
    let key = format!("repos.{repo}.ci_start_minutes");
    set(&with, &store, &key, Some("7"), "flywheel", "slow ci").unwrap();
    let mut without = with.clone();
    without.repos.clear();
    at_start(&without, &store).unwrap();
    let rows = view(&without, &store).unwrap();
    let row = rows.iter().find(|row| row["key"] == key.as_str()).unwrap();
    assert_eq!(row["set"]["value"], "7");
    assert!(
        row["set"]["ignored"]
            .as_str()
            .is_some_and(|why| !why.is_empty())
    );
}

#[test]
fn a_tier_specific_model_key_is_listed_when_the_file_gives_tiers_alone() {
    // The example file gives `fix` a different list for each tier.
    let file = file("");
    let keys: Vec<String> = Key::all(&file).into_iter().map(|key| key.name).collect();
    assert!(keys.contains(&"models.fix.small".to_string()), "{keys:?}");
}

/// An alert key shows as TOML a person can set again: a name, or a list
/// of names; the console prefills it and `yard settings --set` takes it.
#[test]
fn an_alert_key_shows_as_a_toml_role_name_or_list() {
    let dir = crate::testing::TempDir::new("settings", "alert-list");
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    let text = format!(
        "{}\n[roles]\nstandup_chair = \"ops\"\n\n[roles.ops]\n\n[roles.pace]\n",
        crate::config::testing::full("yard.db")
    );
    let file =
        crate::config::testing::parse(&crate::config::testing::team_alerts(&text), &dir).unwrap();
    let clock: std::sync::Arc<dyn crate::ports::clock::Clock> = std::sync::Arc::new(
        crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1_000)),
    );
    let store = Store::open_configured(&file, clock).unwrap();
    let row = |key: &str| {
        let rows = view(&file, &store).unwrap();
        rows.into_iter().find(|row| row["key"] == key).unwrap()
    };
    let before = row("alerts.host");
    assert_eq!(before["value"], "\"switchyard\"");
    assert_eq!(before["file"], "\"switchyard\"");
    let why = refusal(set(
        &file,
        &store,
        "alerts.host",
        Some("[\"ops\", \"nobody\"]"),
        "flywheel",
        "w",
    ));
    assert!(why.contains("nobody"), "{why}");
    set(
        &file,
        &store,
        "alerts.host",
        Some("[\"ops\", \"pace\"]"),
        "flywheel",
        "w",
    )
    .unwrap();
    let after = row("alerts.host");
    assert_eq!(after["value"], "[\"ops\", \"pace\"]");
    assert_eq!(after["file"], "\"switchyard\"");
    assert_eq!(
        in_force(&file, &store).unwrap().alerts.host.names(),
        ["ops", "pace"]
    );
    // What the console prefills is accepted as it stands.
    set(
        &file,
        &store,
        "alerts.host",
        Some(after["value"].as_str().unwrap()),
        "flywheel",
        "again",
    )
    .unwrap();
}

/// A newly opened store takes the set split limit rather than the file default.
#[test]
fn a_store_opened_uses_the_set_split_lines() {
    let dir = crate::testing::TempDir::new("settings", "split-lines");
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    let text = crate::config::testing::team_alerts(&crate::config::testing::full("yard.db"));
    let file = Config::parse(&text, &dir).unwrap();
    let clock: std::sync::Arc<dyn crate::ports::clock::Clock> = std::sync::Arc::new(
        crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1_000)),
    );
    let repo = "example/widgets";
    let store = Store::open_configured(&file, clock.clone()).unwrap();
    assert_eq!(
        store.split_lines(repo).unwrap(),
        file.repos[repo].split_lines
    );
    set(
        &file,
        &store,
        "repos.example/widgets.split_lines",
        Some("1600"),
        "flywheel",
        "larger changes",
    )
    .unwrap();
    assert_eq!(
        in_force(&file, &store).unwrap().repos[repo].split_lines,
        1600
    );
    assert_eq!(store.split_lines(repo).unwrap(), 1600);
    let again = Store::open_configured(&file, clock).unwrap();
    assert_eq!(again.split_lines(repo).unwrap(), 1600);
    set(
        &file,
        &store,
        "repos.example/widgets.split_lines",
        None,
        "flywheel",
        "restore file",
    )
    .unwrap();
    assert_eq!(
        again.split_lines(repo).unwrap(),
        file.repos[repo].split_lines
    );
}

/// The store each request and pass opens routes alerts by the value
/// in force.
#[test]
fn a_store_opened_routes_alerts_by_the_set_value() {
    let dir = crate::testing::TempDir::new("settings", "alerts");
    let dir = dir.to_path_buf();
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    let text = crate::config::testing::team_alerts(&crate::config::testing::full("yard.db"));
    let file = Config::parse(&text, &dir).unwrap();
    let clock: std::sync::Arc<dyn crate::ports::clock::Clock> = std::sync::Arc::new(
        crate::ports::clock::fake::FakeClock::new(crate::types::Timestamp(1_000)),
    );
    let store = Store::open_configured(&file, clock.clone()).unwrap();
    assert_eq!(store.routing().alerts.host, "switchyard");
    set(
        &file,
        &store,
        "alerts.host",
        Some("\"flywheel\""),
        "flywheel",
        "w",
    )
    .unwrap();
    let again = Store::open_configured(&file, clock).unwrap();
    assert_eq!(again.routing().alerts.host, "flywheel");
    // A store kept open follows a later set once its routing is taken
    // again, as the dispatcher does each tick.
    let mut kept = again;
    set(
        &file,
        &store,
        "alerts.host",
        Some("\"switchyard\""),
        "flywheel",
        "back",
    )
    .unwrap();
    kept.set_routing(in_force(&file, &store).unwrap().park_routing())
        .unwrap();
    assert_eq!(kept.routing().alerts.host, "switchyard");
}
