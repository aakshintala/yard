//! Output retention uses job end times and survives a dispatcher restart.
use super::*;
use crate::StoreConfig;

#[test]
fn startup_and_daily_sweep_keep_recent_outputs_across_restart() {
    let (config, _dir) = config("output-retention");
    let fake = Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(
        1_000_000_000,
    )));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let old = store.new_caller_helper("owner", "model").unwrap();
    let recent = store.new_caller_helper("owner", "model").unwrap();
    let day = 86_400_000_i64;
    crate::store::testing::execute(
        &store,
        "UPDATE jobs SET ended_at = ?1 WHERE id = ?2",
        [clock.now().0 - 8 * day, old.id.0],
    );
    crate::store::testing::execute(
        &store,
        "UPDATE jobs SET ended_at = ?1 WHERE id = ?2",
        [clock.now().0 - day, recent.id.0],
    );
    for job in [&old, &recent] {
        let output = config.jobs.state.join(&job.key).join("outputs");
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(output.join("outputs.json"), "{}").unwrap();
        let local = config.jobs.state.join(&job.key);
        std::fs::create_dir_all(local.join("out")).unwrap();
        std::fs::write(local.join("out/file"), "bytes").unwrap();
        std::fs::write(local.join("output-manifest.json"), "{}").unwrap();
    }
    let make = || {
        Dispatcher::new(
            config.clone(),
            clock.clone(),
            Arc::new(Failing),
            Arc::new(Shared::new(1)),
        )
        .unwrap()
    };
    let mut dispatcher = make();
    assert!(!config.jobs.state.join(&old.key).join("outputs").exists());
    assert!(!config.jobs.state.join(&old.key).join("out").exists());
    assert!(
        !config
            .jobs
            .state
            .join(&old.key)
            .join("output-manifest.json")
            .exists()
    );
    assert!(
        config
            .jobs
            .state
            .join(&recent.key)
            .join("out/file")
            .exists()
    );
    assert!(
        config
            .jobs
            .state
            .join(&recent.key)
            .join("output-manifest.json")
            .exists()
    );
    assert!(
        config
            .jobs
            .state
            .join(&recent.key)
            .join("outputs/outputs.json")
            .exists()
    );
    drop(dispatcher);
    dispatcher = make();
    assert!(
        config
            .jobs
            .state
            .join(&recent.key)
            .join("outputs/outputs.json")
            .exists()
    );
    fake.advance(Duration::from_secs(7 * 86_400));
    dispatcher.delete_old_outputs(clock.now());
    assert!(!config.jobs.state.join(&recent.key).join("outputs").exists());
    assert!(!config.jobs.state.join(&recent.key).join("out").exists());
    assert!(
        !config
            .jobs
            .state
            .join(&recent.key)
            .join("output-manifest.json")
            .exists()
    );
}
