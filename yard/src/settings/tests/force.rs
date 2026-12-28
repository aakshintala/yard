//! Settings force tests; edit when that settings behavior changes.

use super::*;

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

/// A runner that picks from the models of the config it was built
/// from and records the model each launch took.
struct Picking {
    config: Config,
    launched: std::rc::Rc<std::cell::RefCell<Vec<(String, u64)>>>,
}

fn fix_spec() -> crate::ports::job_runner::JobSpec {
    crate::ports::job_runner::JobSpec {
        edit: false,
        quota: Default::default(),
        models: None,
        not_harness: Vec::new(),
        head: None,
        builds: None,
        command: None,
        token: None,
        slot: None,
        ticket: crate::types::TicketId(1),
        ticket_kind: crate::store::TicketKind::Task,
        kind: JobKind::Fix,
        worktree: Path::new("w").to_path_buf(),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    }
}

impl crate::ports::job_runner::JobRunner for Picking {
    fn pick(
        &self,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Option<crate::ports::job_runner::Pick> {
        let models = crate::cli::models(&self.config.models);
        let list = models.get(&(spec.kind, spec.tier))?;
        Some(crate::ports::job_runner::live::pick_from(list, spec))
    }
    fn start(
        &self,
        key: &str,
        spec: &crate::ports::job_runner::JobSpec,
    ) -> Result<crate::ports::job_runner::JobHandle, crate::ports::PortError> {
        let chosen = self.pick(spec).and_then(|pick| pick.chosen).unwrap();
        self.launched
            .borrow_mut()
            .push((chosen.model, self.config.jobs.job_timeout_secs));
        Ok(crate::ports::job_runner::JobHandle(key.to_string()))
    }
    fn find(
        &self,
        _: &str,
    ) -> Result<Option<crate::ports::job_runner::JobHandle>, crate::ports::PortError> {
        Ok(None)
    }
    fn stop(&self, _: &str) -> Result<(), crate::ports::PortError> {
        Ok(())
    }
    fn wait(
        &self,
        _: &crate::ports::job_runner::JobHandle,
    ) -> Result<crate::ports::job_runner::JobState, crate::ports::PortError> {
        unreachable!()
    }
    fn result(
        &self,
        _: &crate::ports::job_runner::JobHandle,
    ) -> Result<crate::ports::job_runner::JobResult, crate::ports::PortError> {
        unreachable!()
    }
}

/// The jobs of one pass: the one running keeps its model, and the next
/// launch in the same pass takes the list set meanwhile.
#[test]
fn a_launch_in_a_running_pass_takes_the_list_set_since_the_last() {
    let (store, _) = store();
    let file = file(POOL);
    let launched = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let held = Picking {
        config: in_force(&file, &store).unwrap(),
        launched: launched.clone(),
    };
    // The same source a live pass builds its launches from.
    let fresh = fresh(&file, &store, |config, launch| {
        launch(&Picking {
            config: config.clone(),
            launched: launched.clone(),
        });
        true
    });
    let jobs = crate::ports::job_runner::FreshJobs {
        held: &held,
        fresh: &fresh,
    };
    use crate::ports::job_runner::JobRunner;
    jobs.start("fix-1", &fix_spec()).unwrap();
    set(
        &file,
        &store,
        "models.fix",
        Some("[\"model-a-large\", \"model-a\"]"),
        "flywheel",
        "claude weekly at 9%",
    )
    .unwrap();
    // The job started before the set ran on its own model.
    assert_eq!(launched.borrow()[0].0, "model-a");
    jobs.start("fix-2", &fix_spec()).unwrap();
    assert_eq!(launched.borrow()[1].0, "model-a-large");
    assert_eq!(
        jobs.pick(&fix_spec()).unwrap().chosen.unwrap().model,
        "model-a-large"
    );
}

/// A read of the stored settings that fails after a good one leaves the
/// stored model and timeout in force for the next launch; with no good
/// read yet, the launch is not built and the error goes to the caller.
#[test]
fn a_failed_read_of_the_settings_keeps_the_last_read_for_the_next_launch() {
    let (store, _) = store();
    let file = file(POOL);
    set(
        &file,
        &store,
        "models.fix",
        Some("[\"model-a-large\"]"),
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
    let launched = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let held = Picking {
        config: file.clone(),
        launched: launched.clone(),
    };
    let fresh = fresh(&file, &store, |config, launch| {
        launch(&Picking {
            config: config.clone(),
            launched: launched.clone(),
        });
        true
    });
    let jobs = crate::ports::job_runner::FreshJobs {
        held: &held,
        fresh: &fresh,
    };
    use crate::ports::job_runner::JobRunner;
    jobs.start("fix-1", &fix_spec()).unwrap();
    crate::store::testing::break_settings(&store);
    assert!(store.settings().is_err());
    jobs.start("fix-2", &fix_spec()).unwrap();
    let want = ("model-a-large".to_string(), 7200);
    assert_eq!(*launched.borrow(), [want.clone(), want]);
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
