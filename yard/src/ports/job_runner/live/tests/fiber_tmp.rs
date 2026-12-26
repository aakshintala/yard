//! Fiber activations are refused before a session can start.

use super::temp_dirs::activation;
use super::*;

fn refuses_fiber_activation(name: &str) {
    let setup = Setup::new(name);
    let mut config = setup.config();
    let mut entry = config.harness.table.remove("claude").unwrap();
    entry.carries_env = false;
    config.harness.table.insert("fiber".to_string(), entry);
    let runner = LiveJobRunner::new(config);
    let key = "t-0-activation-1000-9";
    let job = runner
        .start(key, &activation(&setup, 9, "role-token"))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let dir = setup.job_dir(key);
    let error = fs::read_to_string(dir.join("stderr")).unwrap();
    assert!(
        error.contains("fiber") && error.contains("environment"),
        "{error}"
    );
    assert!(!dir.join("session").exists());
    assert!(!dir.join("fiber-session-mark").exists());
}

#[test]
fn a_fiber_activation_is_refused_before_start() {
    refuses_fiber_activation("fiber-activation-refused");
}

#[test]
fn a_resumed_fiber_activation_is_refused_before_start() {
    let setup = Setup::new("fiber-resume-refused");
    let mut config = setup.config();
    let mut entry = config.harness.table.remove("claude").unwrap();
    entry.carries_env = false;
    config.harness.table.insert("fiber".to_string(), entry);
    let runner = LiveJobRunner::new(config);
    let old = "t-0-activation-1000-9";
    let first = runner
        .start(old, &activation(&setup, 9, "role-token"))
        .unwrap();
    assert_eq!(runner.wait(&first).unwrap(), JobState::Failed);
    let old_dir = setup.job_dir(old);
    fs::write(old_dir.join("session"), "s-old").unwrap();
    fs::write(
        old_dir.join("session-tmpdir"),
        setup.root.join("old-tmp").display().to_string(),
    )
    .unwrap();
    let key = "t-0-activation-1000-10";
    let job = runner
        .resume(
            key,
            &first,
            &activation(&setup, 10, "role-token"),
            "continue",
        )
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let dir = setup.job_dir(key);
    let error = fs::read_to_string(dir.join("stderr")).unwrap();
    assert!(
        error.contains("fiber") && error.contains("environment"),
        "{error}"
    );
    assert!(!dir.join("session").exists());
}
