//! The doctor's cargo lines, asked of the runner that builds (D-1067-1).

use std::os::unix::fs::PermissionsExt;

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
