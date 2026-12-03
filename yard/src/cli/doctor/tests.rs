use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::config::testing;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yard-doctor-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn crate_briefs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs")
}

/// An install in `dir` that passes every check: the example config with
/// its paths under `dir`, the crate's briefs, key files, a `delegate` on
/// `[jobs] path`, and a clone with an origin and a commit identity.
fn install(dir: &Path) -> PathBuf {
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let delegate = bin.join("delegate");
    fs::write(&delegate, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&delegate, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir_all(dir.join("keys")).unwrap();
    // Not keys: the doctor only opens them.
    fs::write(dir.join("keys/agents.pem"), "agents").unwrap();
    fs::write(dir.join("keys/reviewer.pem"), "reviewer").unwrap();
    let origin = dir.join("origin.git");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--quiet", "--bare"]);
    let clone = dir.join("clones/example/widgets");
    fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "--quiet"]);
    git(
        &clone,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&clone, &["config", "user.name", "Yard"]);
    git(&clone, &["config", "user.email", "yard@example.invalid"]);
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let text = testing::text("yard.db")
        .replacen("\"briefs\"", &format!("{:?}", crate_briefs()), 1)
        .replacen(
            "check = \"cargo test\"",
            "check = \"test -f widget.txt\"",
            1,
        )
        .replacen(
            "check_tests = \"cargo test -- --exact\"",
            "check_tests = \"cd . && LANG=C true --\"",
            1,
        )
        .replacen(
            "check_env = []",
            &format!("check_env = []\npath = {path:?}"),
            1,
        );
    let config = dir.join("yard.toml");
    fs::write(&config, text).unwrap();
    config
}

fn problems(checks: &[Check]) -> Vec<&str> {
    checks
        .iter()
        .filter(|check| check.problem.is_some())
        .map(|check| check.name.as_str())
        .collect()
}

#[test]
fn a_complete_install_passes_every_check() {
    let dir = temp_dir("complete");
    let path = install(&dir);
    let config = Config::load(&path).unwrap();
    let checks = all_checks(&config);
    assert_eq!(failures(&checks), None);
    let names: Vec<&str> = checks.iter().map(|check| check.name.as_str()).collect();
    for name in [
        "[jobs] state",
        "[jobs] briefs questions.md",
        "[github.agents] key_path",
        "[jobs] delegate",
        "clone example/widgets",
        "example/widgets check: test",
        "example/widgets check_tests: cd",
        "example/widgets check_tests: true",
    ] {
        assert!(names.contains(&name), "{name} not checked: {names:?}");
    }
    assert_eq!(cli(["doctor".into(), "--config".into(), path.into()]), 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_doctor_names_each_missing_piece_and_exits_one() {
    let dir = temp_dir("broken");
    let path = install(&dir);
    fs::remove_file(dir.join("keys/reviewer.pem")).unwrap();
    fs::remove_file(dir.join("bin/delegate")).unwrap();
    git(
        &dir.join("clones/example/widgets"),
        &["config", "user.email", ""],
    );
    let config = Config::load(&path).unwrap();
    let checks = all_checks(&config);
    assert_eq!(
        problems(&checks),
        [
            "[github.reviewer] key_path",
            "[jobs] delegate",
            "clone example/widgets"
        ]
    );
    let clone = &checks
        .iter()
        .find(|check| check.name == "clone example/widgets")
        .unwrap()
        .problem;
    assert!(clone.as_ref().unwrap().contains("user.email"), "{clone:?}");

    fs::remove_dir_all(dir.join("clones/example")).unwrap();
    let checks = all_checks(&config);
    let clone = &checks
        .iter()
        .find(|check| check.name == "clone example/widgets")
        .unwrap()
        .problem;
    assert!(clone.as_ref().unwrap().contains("no clone"), "{clone:?}");
    assert_eq!(cli(["doctor".into(), "--config".into(), path.into()]), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_check_whose_program_is_not_on_the_jobs_path_fails() {
    let dir = temp_dir("program");
    let path = install(&dir);
    let text = fs::read_to_string(&path).unwrap().replacen(
        "check = \"test -f widget.txt\"",
        "check = \"yard-no-such-program test\"",
        1,
    );
    fs::write(&path, text).unwrap();
    let config = Config::load(&path).unwrap();
    let checks = all_checks(&config);
    assert_eq!(
        problems(&checks),
        ["example/widgets check: yard-no-such-program"]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_briefs_directory_fails_the_start_checks() {
    let dir = temp_dir("briefs");
    let path = install(&dir);
    fs::create_dir_all(dir.join("empty")).unwrap();
    let text = fs::read_to_string(&path).unwrap().replacen(
        &format!("{:?}", crate_briefs()),
        "\"empty\"",
        1,
    );
    fs::write(&path, text).unwrap();
    let config = Config::load(&path).unwrap();
    let failed = problems(&start_checks(&config))
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    assert_eq!(failed.len(), brief_files().len(), "{failed:?}");
    assert!(failed.iter().all(|name| name.starts_with("[jobs] briefs ")));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_brief_files_are_the_installed_briefs() {
    let mut installed: Vec<String> = fs::read_dir(crate_briefs())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    installed.sort();
    let mut files = brief_files();
    files.sort();
    assert_eq!(files, installed);
}

#[test]
fn the_example_config_in_a_directory_yardd_cannot_write_fails_naming_each_path() {
    let dir = temp_dir("readonly");
    let etc = dir.join("etc");
    fs::create_dir_all(&etc).unwrap();
    fs::write(etc.join("yard.toml"), testing::text("yard.db")).unwrap();
    fs::set_permissions(&etc, fs::Permissions::from_mode(0o555)).unwrap();
    if fs::write(etc.join("probe"), "").is_ok() {
        // Root writes anywhere: nothing to see here.
        let _ = fs::set_permissions(&etc, fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&dir);
        return;
    }
    let config = Config::load(&etc.join("yard.toml")).unwrap();
    let checks = start_checks(&config);
    let failed = problems(&checks);
    for key in [
        "database",
        "clones",
        "worktrees",
        "[jobs] state",
        "[jobs] check_tmp",
        "[service] socket",
        "[service] backup_dir",
    ] {
        assert!(failed.contains(&key), "{key} passed: {failed:?}");
    }
    let state = checks
        .iter()
        .find(|check| check.name == "[jobs] state")
        .unwrap();
    let problem = state.problem.as_ref().unwrap();
    assert!(problem.contains(&etc.display().to_string()), "{problem}");
    let message = failures(&checks).unwrap();
    assert!(message.contains("[jobs] state: "), "{message}");
    let _ = fs::set_permissions(&etc, fs::Permissions::from_mode(0o755));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_writable_directory_not_yet_made_passes_and_is_not_made() {
    let dir = temp_dir("unmade");
    let deep = dir.join("a/b/c");
    assert_eq!(writable(&deep), Ok(()));
    assert!(!dir.join("a").exists());
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0, "a probe was left");
    let file = dir.join("file");
    fs::write(&file, "").unwrap();
    assert!(writable(&file.join("under")).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn each_simple_command_names_its_program() {
    assert_eq!(programs("cargo test"), ["cargo"]);
    assert_eq!(
        programs("cd yard && RUST_LOG=x cargo test | tee out; true"),
        ["cd", "cargo", "tee", "true"]
    );
}

#[test]
fn jobs_path_is_read_and_reaches_the_job_runner() {
    let dir = temp_dir("path");
    let config = Config::load(&install(&dir)).unwrap();
    let expected = format!("{}:/usr/bin:/bin", dir.join("bin").display());
    assert_eq!(config.jobs.path.as_deref(), Some(expected.as_str()));
    let yard = Path::new("yard");
    let live = crate::cli::live_ports(&config, yard, None).unwrap();
    assert_eq!(live.jobs.path(), Some(std::ffi::OsStr::new(&expected)));

    let text = testing::text("yard.db");
    let unset = Config::parse(&text, &dir).unwrap();
    assert_eq!(unset.jobs.path, None);
    let live = crate::cli::live_ports(&unset, yard, None).unwrap();
    assert_eq!(live.jobs.path(), None);
    let _ = fs::remove_dir_all(&dir);
}
