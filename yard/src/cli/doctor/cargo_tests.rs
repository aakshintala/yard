//! The doctor's cargo lines, asked of the runner that builds (D-1067-1).

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use super::*;
use crate::worker::protocol::{CargoReport, CargoRun};

fn report(user: &str, runs: Vec<CargoRun>) -> CargoReport {
    CargoReport {
        uid: 4242,
        user: user.to_string(),
        repos: runs,
    }
}

fn run(repo: &str, status: Option<i32>, output: &str) -> CargoRun {
    CargoRun {
        repo: repo.to_string(),
        status,
        output: output.to_string(),
    }
}

/// The line names the user the runner reports, never the doctor's own: on
/// the box the doctor runs as yardd's user and builds as the lane user.
#[test]
fn the_cargo_line_names_the_runners_user_not_the_callers() {
    let repos = vec![
        "o/ok".to_string(),
        "o/bad".to_string(),
        "o/gone".to_string(),
    ];
    let checks = cargo_checks(
        &repos,
        Ok(report(
            "lane-user-of-test",
            vec![
                run("o/ok", Some(0), "cargo 1.83.0 (5ffbef321 2024-10-29)"),
                run("o/bad", Some(1), "error: toolchain '1.99' is not installed"),
            ],
        )),
    );
    // SAFETY: geteuid cannot fail.
    let caller = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    assert_eq!(checks[0].name, "o/ok");
    assert_eq!(checks[0].problem, None);
    assert_eq!(
        checks[0].note.as_deref(),
        Some("cargo 1.83.0 (5ffbef321 2024-10-29) as lane-user-of-test")
    );
    let bad = checks[1].problem.as_deref().unwrap();
    assert!(
        bad.contains("as lane-user-of-test") && bad.contains("exited 1"),
        "{bad}"
    );
    assert!(bad.contains("toolchain '1.99'"), "{bad}");
    assert!(!bad.contains(&caller), "{bad}");
    let gone = checks[2].problem.as_deref().unwrap();
    assert!(gone.contains("no answer"), "{gone}");
}

/// A runner that cannot be reached fails every repo's line, naming its
/// socket.
#[test]
fn a_runner_not_answering_fails_each_repo_naming_its_socket() {
    let dir = crate::testing::TempDir::new("doctor", "cargo-no-runner");
    let socket = dir.join("runner.sock");
    let repos = vec!["o/r".to_string(), "o/s".to_string()];
    let checks = cargo_checks(&repos, ask_runner_cargo(&socket, &repos));
    assert_eq!(checks.len(), 2);
    for check in &checks {
        let problem = check.problem.as_deref().unwrap();
        assert!(problem.contains(&socket.display().to_string()), "{problem}");
        assert!(problem.contains("not answering"), "{problem}");
    }
}

/// The doctor asks a live runner, which runs `cargo --version` in the
/// repo's clone on the host's `path` and replies with its own user: a clone
/// it does not have fails, and a repo name that would leave its clones root
/// is refused.
#[test]
fn the_runner_runs_cargo_in_each_clone_and_names_its_own_user() {
    let dir = crate::worker::tests::temp_dir("doctor-cargo");
    let mut config = crate::worker::tests::worker_config(dir.as_ref(), "127.0.0.1:1", "t");
    let bin = dir.as_ref().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let cargo = bin.join("cargo");
    // Prints where it ran, so the test sees it ran in the clone.
    fs::write(
        &cargo,
        "#!/bin/sh\necho \"cargo 9.9.9 (fake) $1 in $PWD\"\n",
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    config.path = bin.display().to_string();
    let clone = config.clones.join("o/r");
    fs::create_dir_all(&clone).unwrap();
    crate::worker::tests::runner_for(&config);
    let repos = vec![
        "o/r".to_string(),
        "o/missing".to_string(),
        "../x".to_string(),
    ];
    let asked = ask_runner_cargo(&config.runner, &repos).unwrap();
    // SAFETY: geteuid cannot fail.
    let own = crate::accounts::user_name(unsafe { libc::geteuid() }).unwrap();
    assert_eq!(asked.user, own);
    let clone = fs::canonicalize(&clone).unwrap();
    assert_eq!(
        asked.repos[0].output,
        format!("cargo 9.9.9 (fake) --version in {}", clone.display())
    );
    let checks = cargo_checks(&repos, Ok(asked));
    assert_eq!(
        checks[0].note.as_deref(),
        Some(
            format!(
                "cargo 9.9.9 (fake) --version in {} as {own}",
                clone.display()
            )
            .as_str()
        )
    );
    assert_eq!(checks[0].problem, None);
    let missing = checks[1].problem.as_deref().unwrap();
    assert!(missing.contains("no clone at"), "{missing}");
    let outside = checks[2].problem.as_deref().unwrap();
    assert!(outside.contains("is not a repo"), "{outside}");
}

fn fake_cargo(dir: &Path, script: &str) -> PathBuf {
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let cargo = bin.join("cargo");
    fs::write(&cargo, script).unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

/// A descendant that keeps cargo's stdout open after cargo ends must not
/// hang the runner: the call returns the exit status and what was read.
#[test]
fn a_descendant_holding_the_pipe_does_not_hang_the_runner() {
    let dir = crate::worker::tests::temp_dir("doctor-cargo-pipe");
    let mut config = crate::worker::tests::worker_config(dir.as_ref(), "127.0.0.1:1", "t");
    config.path = fake_cargo(
        dir.as_ref(),
        "#!/bin/sh\n(sleep 600) &\necho cargo 9.9.9 fake\n",
    )
    .display()
    .to_string()
        + ":/usr/bin:/bin";
    fs::create_dir_all(config.clones.join("o/r")).unwrap();
    crate::worker::tests::runner_for(&config);
    let started = std::time::Instant::now();
    let asked = ask_runner_cargo(&config.runner, &["o/r".to_string()]).unwrap();
    assert!(started.elapsed() < Duration::from_secs(30));
    assert_eq!(asked.repos[0].status, Some(0));
    assert!(asked.repos[0].output.starts_with("cargo 9.9.9"));
}

/// `yard doctor` itself, given a worker config, asks the runner for each
/// configured repo: a clone the runner lacks fails the run.
#[test]
fn doctor_asks_the_runner_named_by_the_worker_config() {
    use super::tests::{install, temp_dir};
    let dir = temp_dir("cargo-cli");
    let yard = install(&dir);
    track(&dir, "Cargo.toml");
    let mut config = crate::worker::tests::worker_config(&dir, "127.0.0.1:1", "t");
    config.path = fake_cargo(&dir, "#!/bin/sh\necho cargo 9.9.9 fake\n")
        .display()
        .to_string();
    let worker = dir.join("worker.toml");
    fs::write(
        &worker,
        format!(
            "yardd = \"127.0.0.1:1\"\nhost = \"lane-host\"\ntoken_file = {:?}\nyard = {:?}\n\
             state = {:?}\ncheck_tmp = {:?}\nclones = {:?}\nworktrees = {:?}\npath = {:?}\n\
             runner = {:?}\n",
            config.token_file,
            config.yard,
            config.state,
            config.check_tmp,
            config.clones,
            config.worktrees,
            config.path,
            config.runner,
        ),
    )
    .unwrap();
    crate::worker::tests::runner_for(&config);
    let ask = || {
        let mut out = Vec::new();
        let code = super::run(
            [
                "doctor".into(),
                "--config".into(),
                yard.clone().into(),
                "--worker-config".into(),
                worker.clone().into(),
            ],
            &mut out,
        );
        (code, String::from_utf8(out).unwrap())
    };
    // The runner has no clone of example/widgets: its cargo line fails,
    // which only a doctor that asked the runner can report.
    let (_, without) = ask();
    assert!(
        without.contains("FAIL example/widgets: cargo --version as")
            && without.contains("no clone"),
        "{without}"
    );
    fs::create_dir_all(config.clones.join("example/widgets")).unwrap();
    let (_, with) = ask();
    assert!(
        with.contains("ok   example/widgets: cargo 9.9.9 fake as "),
        "{with}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Commit `path` to [`super::tests::install`]'s clone and push it.
fn track(dir: &Path, path: &str) {
    let clone = dir.join("clones/example/widgets");
    let file = clone.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, "[workspace]\n").unwrap();
    for args in [
        &["add", path][..],
        &["commit", "--quiet", "-m", "file"],
        &["push", "--quiet", "origin", "main"],
    ] {
        let status = crate::testing::command("git")
            .arg("-C")
            .arg(&clone)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

/// With no `cargo` for the runner to run, a repo that tracks no
/// `Cargo.toml` passes, and one that tracks one, at any depth, fails.
#[test]
fn cargo_is_asked_only_of_a_repo_that_tracks_a_cargo_toml() {
    use super::tests::{install, temp_dir};
    let dir = temp_dir("cargo-toml");
    let yard = Config::load(&install(&dir)).unwrap();
    let mut config = crate::worker::tests::worker_config(&dir, "127.0.0.1:1", "t");
    config.path = dir.join("nothing").display().to_string();
    fs::create_dir_all(config.clones.join("example/widgets")).unwrap();
    crate::worker::tests::runner_for(&config);

    let checks = runner_cargo_checks(&yard, &config.runner);
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].name, "example/widgets");
    assert_eq!(checks[0].problem, None);
    assert_eq!(
        checks[0].note.as_deref(),
        Some("cargo doesn't apply: git tracks no Cargo.toml")
    );

    track(&dir, "crates/widget/Cargo.toml");
    let checks = runner_cargo_checks(&yard, &config.runner);
    assert_eq!(checks.len(), 1);
    let problem = checks[0].problem.as_deref().unwrap();
    assert!(problem.contains("cargo --version as"), "{problem}");
    let _ = fs::remove_dir_all(&dir);
}
