use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::config::testing;

#[test]
fn rented_host_and_key_faults_are_reported_without_key_contents() {
    let dir = temp_dir("rental-keys");
    let text = testing::full("yard.db").replace(
        "[service]\n",
        "[service]\nworker_listen = \"127.0.0.1:7879\"\n",
    ) + "\n[rentals.boat]\nkind = \"boat\"\nkey_path = \"boat.key\"\n[network]\nkind = \"tailscale\"\ntag = \"tag:yard-rented\"\nkey_path = \"network.key\"\n[hosts.rented-1]\nlanes = 1\nbuilds = 1\n[hosts.rented-1.rented]\nrental = \"boat\"\nsize = \"default\"\nmonthly_limit_usd = 40\n";
    let config = Config::parse(&text, &dir).unwrap();
    fs::write(dir.join("network.key"), "secret-content").unwrap();
    fs::set_permissions(dir.join("network.key"), fs::Permissions::from_mode(0o644)).unwrap();
    let checks = rental_checks(&config);
    let problems = checks
        .iter()
        .filter_map(|c| c.problem.as_deref())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(problems.contains("boat.key"));
    assert!(problems.contains("network.key"));
    assert!(problems.contains("mode 644"));
    assert!(problems.contains("renting is not ready"));
    assert!(!problems.contains("secret-content"));
}

pub(super) fn temp_dir(name: &str) -> PathBuf {
    let dir = crate::testing::temp_path(&format!("doctor-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn git(dir: &Path, args: &[&str]) {
    let status = crate::testing::command("git")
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
/// its paths under `dir`, the crate's briefs, key files, each harness's
/// program on `[jobs] path`, and a clone with an origin and a commit
/// identity.
pub(super) fn install(dir: &Path) -> PathBuf {
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    for (program, version) in [("claude", "2.1.337 (Claude Code)"), ("fiber", "0.0.0")] {
        let file = bin.join(program);
        fs::write(&file, format!("#!/bin/sh\necho '{version}'\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::create_dir_all(dir.join("keys")).unwrap();
    // Not keys: the doctor only opens them.
    fs::write(dir.join("keys/agents.pem"), "agents").unwrap();
    fs::write(dir.join("keys/reviewer.pem"), "reviewer").unwrap();
    for key in ["agents", "reviewer"] {
        let key = dir.join(format!("keys/{key}.pem"));
        fs::set_permissions(key, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let origin = dir.join("origin.git");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--quiet", "--bare"]);
    let clone = dir.join("clones/example/widgets");
    fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "--quiet", "-b", "main"]);
    git(
        &clone,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&clone, &["config", "user.name", "Yard"]);
    git(&clone, &["config", "user.email", "yard@example.invalid"]);
    git(
        &clone,
        &["commit", "--quiet", "--allow-empty", "-m", "base"],
    );
    git(&clone, &["push", "--quiet", "origin", "main"]);
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let text = testing::full("yard.db")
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
        .replacen(EXAMPLE_PATH, &format!("path = {path:?}"), 1)
        .replacen(
            "# [console]\n# listen = \"127.0.0.1:7878\"\n",
            "[console]\nlisten = \"127.0.0.1:7878\"\n",
            1,
        );
    let config = dir.join("yard.toml");
    fs::write(&config, text).unwrap();
    config
}

/// The example's `[jobs] path` line, which [`install`] replaces.
const EXAMPLE_PATH: &str =
    "path = \"/var/lib/yard/.cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin\"";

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
        "[harness.claude] claude",
        "[harness.fiber] fiber",
        "clone example/widgets",
        "example/widgets check: test",
        "example/widgets check_tests: cd",
        "example/widgets check_tests: true",
        "[console] signed_writes = false",
        "network API address for jobs in process",
    ] {
        assert!(names.contains(&name), "{name} not checked: {names:?}");
    }
    assert_eq!(cli(["doctor".into(), "--config".into(), path.into()]), 0);
    let _ = fs::remove_dir_all(&dir);
}

/// setup.md section 8: no repo and no `[github]` is a whole install, and
/// the doctor says GitHub is not connected yet as a note.
#[test]
fn an_install_with_no_github_passes_with_a_note() {
    let dir = temp_dir("unconnected");
    let path = install(&dir);
    let text = testing::unconnected(&fs::read_to_string(&path).unwrap());
    fs::write(&path, text).unwrap();
    fs::remove_dir_all(dir.join("keys")).unwrap();
    let config = Config::load(&path).unwrap();
    let checks = all_checks(&config);
    assert_eq!(failures(&checks), None);
    let github: Vec<&Check> = checks
        .iter()
        .filter(|check| check.name.contains("GitHub") || check.name.starts_with("[github"))
        .collect();
    assert_eq!(github.len(), 1);
    assert_eq!(github[0].name, "GitHub");
    assert_eq!(github[0].note.as_deref(), Some("not connected yet"));
    assert_eq!(cli(["doctor".into(), "--config".into(), path.into()]), 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_doctor_names_each_missing_piece_and_exits_one() {
    let dir = temp_dir("broken");
    let path = install(&dir);
    fs::remove_file(dir.join("keys/reviewer.pem")).unwrap();
    fs::remove_file(dir.join("bin/claude")).unwrap();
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
            "[harness.claude] claude",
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

/// A repo whose base branch is `develop`: the clone is checked against
/// origin's `develop`, not `main`.
#[test]
fn the_clone_is_checked_against_the_repos_base_branch() {
    let dir = temp_dir("develop");
    let path = install(&dir);
    let clone = dir.join("clones/example/widgets");
    git(&clone, &["push", "--quiet", "origin", "main:develop"]);
    git(&clone, &["push", "--quiet", "origin", "--delete", "main"]);
    let clone_problem = |config: &Config| {
        all_checks(config)
            .into_iter()
            .find(|check| check.name == "clone example/widgets")
            .unwrap()
            .problem
    };
    let config = Config::load(&path).unwrap();
    assert_eq!(config.repos["example/widgets"].base_branch, "main");
    let problem = clone_problem(&config);
    assert!(
        problem
            .as_ref()
            .unwrap()
            .contains("origin has no refs/heads/main"),
        "{problem:?}"
    );

    let text = fs::read_to_string(&path).unwrap().replacen(
        "base_branch = \"main\"",
        "base_branch = \"develop\"",
        1,
    );
    fs::write(&path, text).unwrap();
    let config = Config::load(&path).unwrap();
    assert_eq!(config.repos["example/widgets"].base_branch, "develop");
    assert_eq!(clone_problem(&config), None);
    let _ = fs::remove_dir_all(&dir);
}

/// `ls-remote` matches a pattern against ref tails: origin's
/// `other/refs/heads/main` is not its `refs/heads/main`.
#[test]
fn a_branch_whose_name_ends_in_the_base_branchs_ref_is_not_the_base_branch() {
    let dir = temp_dir("nested-ref");
    let path = install(&dir);
    let clone = dir.join("clones/example/widgets");
    git(
        &clone,
        &["push", "--quiet", "origin", "main:other/refs/heads/main"],
    );
    git(&clone, &["push", "--quiet", "origin", "--delete", "main"]);
    let config = Config::load(&path).unwrap();
    let problem = all_checks(&config)
        .into_iter()
        .find(|check| check.name == "clone example/widgets")
        .unwrap()
        .problem;
    assert!(
        problem
            .as_ref()
            .is_some_and(|text| text.contains("origin has no refs/heads/main")),
        "{problem:?}"
    );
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

/// The doctor looks a check's program up on `[jobs] path`, not on its own
/// `PATH`: `sh` is on this process's, and not on a `[jobs] path` that
/// names only the install's own `bin` (settings.md, "What a check runs
/// with").
#[test]
fn a_check_program_on_the_doctors_own_path_but_not_on_the_jobs_path_is_named() {
    let dir = temp_dir("own-path");
    let path = install(&dir);
    let bin = dir.join("bin");
    let text = fs::read_to_string(&path)
        .unwrap()
        .replacen(":/usr/bin:/bin", "", 1)
        .replacen(
            "check = \"test -f widget.txt\"",
            "check = \"sh -c true\"",
            1,
        );
    fs::write(&path, text).unwrap();
    let config = Config::load(&path).unwrap();
    assert_eq!(config.jobs.path, bin.to_str().unwrap());
    assert!(
        crate::testing::find_tool("sh").is_some(),
        "the test's own PATH holds sh"
    );
    let checks = all_checks(&config);
    assert!(
        problems(&checks).contains(&"example/widgets check: sh"),
        "{checks:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_clear_below_gb_under_the_lanes_floor_is_a_note_not_a_refusal() {
    let dir = temp_dir("clear-below");
    let path = install(&dir);
    let mut config = Config::load(&path).unwrap();
    let worktrees = config.worktrees.clone();
    let host = config.hosts.get_mut("lane-host").unwrap();
    host.disks = vec![crate::gauges::DiskFloor {
        path: worktrees,
        min_free_gb: 50,
    }];
    host.clear_below_gb = Some(30);
    // The config still loads: the setting is harmless, so refusing it
    // would stop a running install.
    let checks = all_checks(&config);
    assert_eq!(failures(&checks), None);
    let check = checks
        .iter()
        .find(|check| check.name == "[hosts.lane-host] clear_below_gb")
        .unwrap();
    let note = check.note.as_deref().unwrap();
    assert!(note.contains("no effect"), "{note}");
    assert!(note.contains("30"), "{note}");
    assert!(note.contains("50"), "{note}");
    // At or above the floor there is nothing to say.
    config.hosts.get_mut("lane-host").unwrap().clear_below_gb = Some(50);
    let checks = all_checks(&config);
    let check = checks
        .iter()
        .find(|check| check.name == "[hosts.lane-host] clear_below_gb")
        .unwrap();
    assert_eq!(check.problem, None);
    assert_eq!(check.note, None);
    let _ = fs::remove_dir_all(&dir);
}

/// yardd's status with `lane-host` connected and holding `reading` from its
/// worker, or no reading.
fn status_with(reading: Option<crate::gauges::Gauges>) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({"hosts": [{
        "name": "lane-host",
        "connected": true,
        "guards": {"gauges": reading},
    }]}))
}

/// A worker's reading: its lanes disk reports `floor_gb` as its floor, and
/// its own `clear_below_gb`.
fn worker_reading(floor_gb: u64, clear_below_gb: u64) -> crate::gauges::Gauges {
    crate::gauges::Gauges {
        disks: vec![crate::gauges::DiskGauge {
            path: "worktrees".to_string(),
            free_gb: 60,
            min_free_gb: floor_gb,
            lanes: true,
            unreadable: false,
        }],
        clear_below_gb,
        ..Default::default()
    }
}

#[test]
fn a_worker_host_is_checked_against_the_floor_its_worker_reports() {
    let dir = temp_dir("worker-floor");
    let path = install(&dir);
    let mut config = Config::load(&path).unwrap();
    let host = config.hosts.get_mut("lane-host").unwrap();
    host.worker_token = Some(PathBuf::from("keys/lane-host.token"));
    // yardd's own config says 50 GB; the worker's reading is what counts.
    host.disks = vec![crate::gauges::DiskFloor {
        path: config.worktrees.clone(),
        min_free_gb: 50,
    }];
    let check = |config: &mut Config, set: Option<u64>, reading: Option<crate::gauges::Gauges>| {
        config.hosts.get_mut("lane-host").unwrap().clear_below_gb = set;
        clear_below_checks(config, &status_with(reading))
            .into_iter()
            .find(|check| check.name == "[hosts.lane-host] clear_below_gb")
            .unwrap()
    };
    // Set to 65 under the worker's 80 GB floor: warned, though yardd's 50
    // would not warn.
    let c = check(&mut config, Some(65), Some(worker_reading(80, 30)));
    assert_eq!(c.problem, None);
    let note = c.note.as_deref().unwrap();
    assert!(note.contains("of 65 GB"), "{note}");
    assert!(note.contains("80 GB floor"), "{note}");
    // Set to 65 under a worker floor of 20: nothing to say.
    let c = check(&mut config, Some(65), Some(worker_reading(20, 30)));
    assert_eq!(c.note, None);
    // Unset: the worker's own 30 GB is the value, under its 50 GB floor.
    let c = check(&mut config, None, Some(worker_reading(50, 30)));
    let note = c.note.as_deref().unwrap();
    assert!(note.contains("of 30 GB"), "{note}");
    assert!(note.contains("50 GB floor"), "{note}");
    // Unset under a floor of 20: 30 GB is at or above it.
    let c = check(&mut config, None, Some(worker_reading(20, 30)));
    assert_eq!(c.note, None);
    // No reading yet: not checked, and no floor is substituted.
    let c = check(&mut config, Some(65), None);
    assert_eq!(c.problem, None);
    let note = c.note.as_deref().unwrap();
    assert!(note.starts_with("not checked"), "{note}");
    assert!(!note.contains("no effect"), "{note}");
    // yardd's status unavailable: the same, saying why.
    let checks = clear_below_checks(&config, &Err("yardd is not running".to_string()));
    let c = checks
        .iter()
        .find(|check| check.name == "[hosts.lane-host] clear_below_gb")
        .unwrap();
    assert!(c.note.as_deref().unwrap().contains("yardd is not running"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_worker_toml_clear_below_gb_under_its_floor_is_a_note() {
    let dir = temp_dir("worker-clear-below");
    let mut worker = crate::worker::tests::worker_config(&dir, "127.0.0.1:1", "t");
    worker.disks = vec![crate::gauges::DiskFloor {
        path: worker.worktrees.clone(),
        min_free_gb: 50,
    }];
    worker.clear_below_gb = 30;
    let checks = super::worker_checks(&worker);
    let note = checks[0].note.as_deref().unwrap();
    assert_eq!(checks[0].problem, None);
    assert!(note.contains("no effect") && note.contains("30") && note.contains("50"));
    worker.clear_below_gb = 50;
    assert_eq!(super::worker_checks(&worker)[0].note, None);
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
    assert!(
        failed
            .iter()
            .any(|name| name == "[jobs] briefs job-worktree.md")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_brief_files_are_the_installed_briefs() {
    let mut installed: Vec<String> = fs::read_dir(crate_briefs())
        .unwrap()
        .map(|entry| entry.unwrap())
        // What an install copies: the files, not the methods' source folder.
        .filter(|entry| entry.path().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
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
    fs::write(etc.join("yard.toml"), testing::full("yard.db")).unwrap();
    fs::set_permissions(&etc, fs::Permissions::from_mode(0o555)).unwrap();
    if fs::write(etc.join("probe"), "").is_ok() {
        eprintln!("skipped: root writes a mode 555 directory");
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
    // Punctuation and spaces inside quotes split nothing.
    assert_eq!(programs("printf '%s|%s' a b"), ["printf"]);
    // Nor do escaped ones.
    assert_eq!(programs("printf foo\\; yard-no-such-program"), ["printf"]);
    assert_eq!(programs("echo \"a\\\" | b\" && true"), ["echo", "true"]);
    assert_eq!(
        programs("FLAGS='-a -b' \"my tool\" x && echo \"a; b\""),
        ["my tool", "echo"]
    );
}

#[test]
fn shell_keywords_are_skipped_and_the_command_after_them_checked() {
    assert_eq!(
        programs("if test -f x; then cargo test; elif ! grep a b; then :; else time make; fi"),
        ["test", "cargo", "grep", ":", "make"]
    );
    assert_eq!(
        programs("for f in a b; do echo $f; done; while true; do sleep 1; done"),
        ["echo", "true", "sleep"]
    );
    assert_eq!(
        programs("case $x in a) foo;; esac; { X=1 ls; }; until false; do :; done"),
        ["ls", "false", ":"]
    );
    assert_eq!(programs("X=1; then Y=2 make"), ["make"]);
}

#[test]
fn a_quoted_keyword_is_a_command_name() {
    assert_eq!(programs("\"if\" --help"), ["if"]);
    assert_eq!(
        programs("'then' x; \\do y; fo\"r\" z"),
        ["then", "do", "for"]
    );
    assert_eq!(programs("\"fi\""), ["fi"]);
}

#[test]
fn time_takes_its_flags() {
    assert_eq!(programs("time -p cargo test"), ["cargo"]);
    assert_eq!(
        programs("time -p -- cargo test && time make"),
        ["cargo", "make"]
    );
}

#[test]
fn a_check_with_shell_keywords_passes() {
    let dir = temp_dir("keywords");
    let path = install(&dir);
    let text = fs::read_to_string(&path).unwrap().replacen(
        "check = \"test -f widget.txt\"",
        "check = \"if test -f widget.txt; then true; fi\"",
        1,
    );
    fs::write(&path, text).unwrap();
    let config = Config::load(&path).unwrap();
    assert_eq!(problems(&all_checks(&config)), Vec::<&str>::new());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_harness_program_this_user_cannot_execute_fails() {
    let dir = temp_dir("noexec");
    let path = install(&dir);
    // Group may execute it, its owner (this user) may not.
    let claude = dir.join("bin/claude");
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o670)).unwrap();
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: root executes anything with an execute bit");
        let _ = fs::remove_dir_all(&dir);
        return;
    }
    let config = Config::load(&path).unwrap();
    assert_eq!(problems(&all_checks(&config)), ["[harness.claude] claude"]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_key_path_must_be_a_private_regular_file() {
    let dir = temp_dir("keys");
    let path = install(&dir);
    let agents = dir.join("keys/agents.pem");
    fs::set_permissions(&agents, fs::Permissions::from_mode(0o640)).unwrap();
    fs::remove_file(dir.join("keys/reviewer.pem")).unwrap();
    fs::create_dir(dir.join("keys/reviewer.pem")).unwrap();
    let config = Config::load(&path).unwrap();
    let checks = all_checks(&config);
    assert_eq!(
        problems(&checks),
        ["[github.agents] key_path", "[github.reviewer] key_path"]
    );
    let problem = |name: &str| {
        let check = checks.iter().find(|check| check.name == name).unwrap();
        check.problem.clone().unwrap()
    };
    assert!(problem("[github.agents] key_path").contains("mode 640"));
    assert!(problem("[github.reviewer] key_path").contains("not a regular file"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_existing_database_yardd_cannot_write_fails_the_start_checks() {
    let dir = temp_dir("database");
    let path = install(&dir);
    let database = dir.join("yard.db");
    fs::write(&database, "").unwrap();
    fs::set_permissions(&database, fs::Permissions::from_mode(0o444)).unwrap();
    if OpenOptions::new().write(true).open(&database).is_ok() {
        eprintln!("skipped: root writes a mode 444 file");
        let _ = fs::remove_dir_all(&dir);
        return;
    }
    let config = Config::load(&path).unwrap();
    assert_eq!(problems(&start_checks(&config)), ["database"]);
    fs::set_permissions(&database, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(problems(&start_checks(&config)), Vec::<&str>::new());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_shell_builtin_is_not_a_harness_program() {
    let dir = temp_dir("builtin");
    let path = install(&dir);
    let bin = dir.join("bin");
    let text = fs::read_to_string(&path)
        .unwrap()
        .replacen("program = \"claude\"", "program = \"true\"", 1)
        .replacen(":/usr/bin:/bin", "", 1);
    fs::write(&path, text).unwrap();
    let config = Config::load(&path).unwrap();
    assert_eq!(config.jobs.path, bin.to_str().unwrap());
    let checks = all_checks(&config);
    assert!(
        problems(&checks).contains(&"[harness.claude] true"),
        "{checks:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn jobs_path_is_read_and_reaches_the_job_runner() {
    let dir = temp_dir("path");
    let config = Config::load(&install(&dir)).unwrap();
    let expected = format!("{}:/usr/bin:/bin", dir.join("bin").display());
    assert_eq!(config.jobs.path, expected);
    let yard = Path::new("yard");
    let live = crate::cli::live_ports(&config, yard, None, &Default::default()).unwrap();
    assert_eq!(live.jobs.path(), std::ffi::OsStr::new(&expected));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_key_credential_is_checked_by_asking_yardd() {
    let app = crate::config::App {
        app_id: 1,
        key_path: None,
        key_credential: Some("agents.pem".to_string()),
    };
    let loaded = key_check("agents", &app, &|| Ok(vec!["agents".to_string()]));
    assert_eq!(loaded.name, "[github.agents] key_credential");
    assert_eq!((loaded.problem, loaded.note), (None, None));

    let missing = key_check("agents", &app, &|| Ok(vec!["reviewer".to_string()]));
    assert!(missing.problem.unwrap().contains("did not load"));

    let down = key_check(
        "agents",
        &app,
        &|| Err("yardd is not answering".to_string()),
    );
    assert_eq!(down.problem, None);
    let note = down.note.unwrap();
    assert!(note.contains("cannot check"), "{note}");
    assert!(note.contains("systemd loads the key"), "{note}");

    for (result, expected) in [
        (Ok(vec!["outside".to_string()]), "loaded"),
        (Ok(vec![]), "not loaded; manual fallback available"),
        (
            Err("unavailable".to_string()),
            "cannot check: yardd is not answering; manual fallback available",
        ),
    ] {
        let check = outside_key_check(&|| result.clone());
        assert_eq!(check.problem, None);
        assert_eq!(check.note.as_deref(), Some(expected));
    }
}

/// Each harness is listed with its program and the version it reports, and
/// its program must be on the jobs' `PATH`: `yard supervise` starts it.
#[test]
fn each_harness_is_listed_with_its_program_and_version() {
    let dir = temp_dir("harness");
    let path = install(&dir);
    let claude = dir.join("bin/claude");
    let config = Config::load(&path).unwrap();
    let checks = all_checks(&config);
    assert_eq!(failures(&checks), None);
    let found = checks
        .iter()
        .find(|check| check.name == "[harness.claude] claude")
        .unwrap();
    assert_eq!(
        found.note.as_deref(),
        Some(format!("{}: version 2.1.337 (Claude Code)", claude.display()).as_str())
    );
    assert!(!checks.iter().any(|check| check.name.contains("delegate")));

    fs::remove_file(&claude).unwrap();
    let config = Config::load(&path).unwrap();
    assert_eq!(problems(&all_checks(&config)), ["[harness.claude] claude"]);
    let _ = fs::remove_dir_all(&dir);
}

/// Doctor lists the hashes whose bytes are gone as a failure, and the
/// stored hashes no file uses as a note.
#[test]
fn the_doctor_lists_missing_and_unused_file_hashes() {
    use std::sync::Arc;
    let dir = temp_dir("files");
    let path = install(&dir);
    let mut config = Config::load(&path).unwrap();
    for host in config.hosts.values_mut() {
        host.disks.push(crate::gauges::DiskFloor {
            path: dir.clone(),
            min_free_gb: 0,
        });
    }
    let clock = Arc::new(crate::ports::clock::fake::FakeClock::new(
        crate::types::Timestamp(1_000),
    ));
    let store = crate::store::Store::open(&config.database, clock).unwrap();
    let limits = config.file_limits();
    let files = |checks: &[Check]| {
        let check = checks.iter().find(|check| check.name == "files").unwrap();
        (check.problem.clone(), check.note.clone())
    };
    assert_eq!(files(&all_checks(&config)), (None, None));

    store
        .add_file("kept.txt", b"kept", "surveyor", &limits)
        .unwrap();
    let gone = store
        .add_file("gone.txt", b"gone", "surveyor", &limits)
        .unwrap();
    let stray = crate::service::owner::sha256_hex(b"stray");
    fs::write(store.files_dir().unwrap().join(&stray), b"stray").unwrap();
    let gone_hash = crate::service::owner::sha256_hex(b"gone");
    fs::remove_file(store.files_dir().unwrap().join(&gone_hash)).unwrap();
    assert_eq!(gone.size, 4);

    // Both are found at once: the missing one fails and the stray one is
    // still listed.
    let (problem, note) = files(&all_checks(&config));
    let problem = problem.unwrap();
    assert!(problem.contains(&gone_hash), "{problem}");
    let note = note.unwrap();
    assert!(note.contains(&stray), "{note}");
    fs::write(store.files_dir().unwrap().join(&gone_hash), b"gone").unwrap();
    let (problem, note) = files(&all_checks(&config));
    assert_eq!(problem, None);
    let note = note.unwrap();
    assert!(note.contains(&stray) && note.contains("1 hashes"), "{note}");
    let _ = fs::remove_dir_all(&dir);
}

/// A config whose jobs run in process needs an address for its network
/// API, which those jobs reach `yardd` at: with neither `[client] url` nor
/// `[console] listen`, the doctor fails naming both. With every host on a
/// worker, the check does not apply and passes.
#[test]
fn the_doctor_fails_a_config_that_runs_jobs_in_process_with_no_api_address() {
    let dir = temp_dir("no-api");
    let path = install(&dir);
    let name = "network API address for jobs in process";
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("\n[console]\nlisten = "), "{text}");
    let check = |config: &Config| {
        all_checks(config)
            .into_iter()
            .find(|check| check.name == name)
            .unwrap()
    };

    let listen = check(&Config::load(&path).unwrap());
    assert_eq!(listen.problem, None);
    assert_eq!(listen.note.as_deref(), Some("http://127.0.0.1:7878"));

    let client = text.replacen(
        "# url = \"https://box.example.ts.net\"",
        "url = \"https://box.example.ts.net\"",
        1,
    );
    fs::write(&path, &client).unwrap();
    let url = check(&Config::load(&path).unwrap());
    assert_eq!(url.note.as_deref(), Some("https://box.example.ts.net"));

    let none = text.replacen("[console]\nlisten = \"127.0.0.1:7878\"\n", "", 1);
    fs::write(&path, &none).unwrap();
    let config = Config::load(&path).unwrap();
    let missing = check(&config);
    let problem = missing.problem.unwrap();
    assert!(problem.contains("[client] url"), "{problem}");
    assert!(problem.contains("[console] listen"), "{problem}");
    assert_eq!(problems(&all_checks(&config)), [name]);
    assert_eq!(
        cli(["doctor".into(), "--config".into(), path.clone().into()]),
        1
    );

    // Every host on a worker: no job runs in process.
    let remote = none
        .replacen(
            "[hosts.lane-host]\n",
            "[hosts.lane-host]\nworker_token = \"worker.token\"\n",
            1,
        )
        .replacen(
            "\n[service]\n",
            "\n[service]\nworker_listen = \"127.0.0.1:0\"\n",
            1,
        );
    fs::write(&path, &remote).unwrap();
    let mut config = Config::load(&path).unwrap();
    assert!(!config.runs_in_process());
    // A config with no role cannot load: take them out of the loaded one.
    config.roles = None;
    let skipped = check(&config);
    assert_eq!(skipped.problem, None);
    assert!(skipped.note.unwrap().starts_with("not applicable"));
    let _ = fs::remove_dir_all(&dir);
}

/// The amendment of 2026-12-06: `yard doctor` reports a configured repo
/// that allows auto-merge, as GitHub answers, as a problem, since
/// `yard review trust-on` is refused while one does.
#[test]
fn doctor_reports_a_repo_that_allows_auto_merge() {
    use crate::ports::github::fake::FakeCodeHost;
    let github = FakeCodeHost::new();
    github.set_allows_auto_merge("example/open", true);
    let repos = [
        (
            "example/open".to_string(),
            &github as &dyn crate::ports::github::GitHub,
        ),
        ("example/closed".to_string(), &github),
    ];
    let checks = repos.map(|(repo, github)| {
        auto_merge_check(
            &repo,
            github.allows_auto_merge(&repo).map_err(|e| e.to_string()),
        )
    });
    assert_eq!(checks.len(), 2);
    assert_eq!(checks[0].name, "example/open auto-merge off");
    let problem = checks[0].problem.as_deref().unwrap();
    assert!(
        problem.contains("example/open allows auto-merge"),
        "{problem}"
    );
    assert_eq!(checks[1].name, "example/closed auto-merge off");
    assert_eq!(checks[1].problem, None);
    assert_eq!(checks[1].note, None);
}

#[test]
fn a_milestones_list_in_the_config_is_named_as_no_longer_read() {
    let dir = temp_dir("milestones");
    let path = install(&dir);
    let mut config = Config::load(&path).unwrap();
    assert!(
        !all_checks(&config)
            .iter()
            .any(|c| c.name.contains("milestones"))
    );
    config.repos.get_mut("example/widgets").unwrap().milestones = vec!["v1".to_string()];
    let checks = all_checks(&config);
    let check = checks
        .iter()
        .find(|check| check.name == "[repos.\"example/widgets\"] milestones")
        .unwrap();
    assert_eq!(check.problem, None);
    assert!(check.note.as_deref().unwrap().starts_with("no longer read"));
    let _ = fs::remove_dir_all(&dir);
}

/// Identities 22: doctor gives each worker host's token a line from the
/// store, and with this host's worker config names a worker and runner
/// that share a user and a token directory the worker cannot write.
#[test]
fn doctor_says_how_each_worker_token_stands_and_who_can_read_it() {
    let dir = temp_dir("worker-token");
    let text = testing::full("yard.db")
        .replacen(
            "[hosts.lane-host]\n",
            "[hosts.lane-host]\nworker_token = \"yardd-worker.token\"\n",
            1,
        )
        .replacen(
            "\n[service]\n",
            "\n[service]\nworker_listen = \"127.0.0.1:0\"\n",
            1,
        );
    let config = Config::parse(&text, &dir).unwrap();
    let line = |checks: &[Check]| {
        let check = checks
            .iter()
            .find(|check| check.name == "worker token (host lane-host)")
            .unwrap();
        (check.problem.clone(), check.note.clone())
    };
    // No store yet: nothing is opened or made.
    let (problem, note) = line(&token_checks(&config, None));
    assert_eq!(problem, None);
    assert!(note.unwrap().contains("no store"));
    assert!(!config.database.exists());

    let store = crate::store::Store::open_configured(
        &config,
        std::sync::Arc::new(crate::ports::clock::SystemClock),
    )
    .unwrap();
    assert_eq!(
        line(&token_checks(&config, None)).0.as_deref(),
        Some("worker token not issued: its pushes are refused")
    );
    let now = store.now().0;
    store
        .issue_token(
            &crate::store::NewToken {
                identity: "worker:lane-host".to_string(),
                hash: crate::service::actor::hash("yard_worker_doctor-test-token"),
                scope: serde_json::json!({}),
                bind_uid: None,
                ticket: None,
                claim_gen: None,
                expires_at: Some(crate::types::Timestamp(now + 3 * 86_400_000 + 3_600_000)),
            },
            "admin",
        )
        .unwrap();
    let (problem, note) = line(&token_checks(&config, None));
    assert_eq!(problem, None);
    assert_eq!(note.as_deref(), Some("worker token expires in 3 days"));

    // This test's user owns the token, the runner's socket and the
    // directory: jobs can read the token, and the worker can rotate it.
    fs::create_dir_all(dir.join("worker")).unwrap();
    fs::write(dir.join("worker/worker.token"), "token").unwrap();
    fs::write(dir.join("runner.sock"), "").unwrap();
    let worker = crate::worker::WorkerConfig::parse(
        "yardd = \"127.0.0.1:7979\"\nhost = \"lane-host\"\ntoken_file = \"worker/worker.token\"\n\
         path = \"/usr/bin:/bin\"\nrunner = \"runner.sock\"\nyard = \"yard\"\nstate = \"lane/jobs\"\n\
         check_tmp = \"lane/tmp\"\nclones = \"lane/clones\"\nworktrees = \"lane/worktrees\"\n",
        &dir,
    )
    .unwrap();
    let checks = token_checks(&config, Some(&worker));
    let shared = checks
        .iter()
        .find(|check| check.name == "worker and runner users")
        .unwrap();
    assert!(
        shared
            .problem
            .as_deref()
            .unwrap()
            .starts_with("jobs on this host can read the worker's token")
    );
    let rotates = checks
        .iter()
        .find(|check| check.name.starts_with("worker token directory"))
        .unwrap();
    assert_eq!(rotates.problem, None);

    // The same owner is not enough: a directory the owner cannot write is
    // not the worker's to rotate in.
    fs::set_permissions(dir.join("worker"), fs::Permissions::from_mode(0o500)).unwrap();
    let checks = token_checks(&config, Some(&worker));
    fs::set_permissions(dir.join("worker"), fs::Permissions::from_mode(0o700)).unwrap();
    let rotates = checks
        .iter()
        .find(|check| check.name.starts_with("worker token directory"))
        .unwrap();
    // Root writes anywhere.
    if unsafe { libc::geteuid() } != 0 {
        assert!(
            rotates
                .problem
                .as_deref()
                .unwrap()
                .starts_with("cannot rotate:"),
            "{:?}",
            rotates.problem
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

/// A directory is the worker's to write by its mode for the worker's own
/// user, group and others, not by who owns it.
#[test]
fn a_directory_is_writable_by_the_mode_the_user_has_on_it() {
    let dir = temp_dir("dir-mode");
    let me = unsafe { libc::geteuid() };
    if me == 0 {
        return;
    }
    let at = |mode: u32| {
        fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
        (can_write_dir(&dir, me), can_write_dir(&dir, me + 4_000_000))
    };
    // Owner: needs write and search, whatever the others have.
    assert_eq!(at(0o700), (true, false));
    assert_eq!(at(0o500), (false, false));
    assert_eq!(at(0o600), (false, false));
    assert_eq!(at(0o077), (false, true));
    // Another user, in neither owner nor group: the others' bits.
    assert_eq!(at(0o707), (true, true));
    assert_eq!(at(0o770), (true, false));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!can_write_dir(&dir.join("missing"), me));
    // The user's own groups include its primary group.
    assert!(!groups_of(me).is_empty());
}

/// A plain `yard doctor` on a lane host reads the installed worker config,
/// so the worker and runner check is not left out for want of a flag.
#[test]
fn a_plain_doctor_reads_the_installed_worker_config() {
    let dir = temp_dir("worker-config-path");
    let installed = dir.join("worker.toml");
    let named = dir.join("other.toml");
    assert_eq!(worker_config_path(None, &installed), None);
    fs::write(&installed, "").unwrap();
    assert_eq!(
        worker_config_path(None, &installed),
        Some(installed.as_path())
    );
    assert_eq!(
        worker_config_path(Some(&named), &installed),
        Some(named.as_path())
    );
}

#[test]
fn doctor_reports_an_installation_that_cannot_mark_a_draft_ready() {
    let grant = |access: &str| {
        Ok(std::collections::BTreeMap::from([(
            "pull_requests".to_string(),
            access.to_string(),
        )]))
    };
    let check = ready_access_check("o/r", grant("write"));
    assert_eq!(check.problem, None);
    let check = ready_access_check("o/r", grant("read"));
    let problem = check.problem.expect("read cannot mark a PR ready");
    assert!(problem.contains("pull_requests: read"), "{problem}");
    let check = ready_access_check("o/r", Ok(Default::default()));
    assert!(
        check
            .problem
            .expect("no grant")
            .contains("pull_requests: none")
    );
    // A key doctor cannot read is a note: yardd may still hold it.
    let check = ready_access_check("o/r", Err("no key".to_string()));
    assert_eq!(check.problem, None);
    assert_eq!(check.note.as_deref(), Some("cannot check: no key"));
}

/// The check of a repo reads yardd's answer, not GitHub with a key of the
/// CLI's own: a repo yardd says allows auto-merge is a problem, one it could
/// not read is a "cannot check", and neither needs `key_path`.
#[test]
fn doctor_reports_auto_merge_from_yardds_answer() {
    let open = auto_merge_check("example/open", Ok(true));
    assert!(open.problem.unwrap().contains("allows auto-merge"));
    let closed = auto_merge_check("example/closed", Ok(false));
    assert_eq!((closed.problem, closed.note), (None, None));
    let unread = auto_merge_check("example/x", Err("yardd is not answering".to_string()));
    assert!(unread.note.unwrap().contains("cannot check"));

    let dir = temp_dir("auto-merge-live");
    let mut config = Config::load(&install(&dir)).unwrap();
    config.github.as_mut().unwrap().agents.key_path = None;
    config.service.socket = dir.join("none.sock");
    let lines = auto_merge_live(&config, &ask_repos(&config));
    assert!(lines.iter().all(|c| c.name.ends_with("auto-merge off")));
    assert!(lines.iter().all(|c| {
        c.note
            .as_deref()
            .is_some_and(|n| n.contains("yardd is not answering"))
    }));
}

/// Whether another process finds a read lock on the store's main file in the
/// range SQLite's SHARED lock takes (`PENDING_BYTE + 2`, 510 bytes). It asks
/// from a forked child with a descriptor of its own: `F_GETLK` skips the
/// asker's own locks.
fn shared_lock_held(database: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(database.as_os_str().as_bytes()).unwrap();
    // SAFETY: the child calls only async-signal-safe functions before
    // `_exit`, as `fork` in a threaded process requires.
    unsafe {
        match libc::fork() {
            -1 => panic!("fork failed"),
            0 => {
                let fd = libc::open(name.as_ptr(), libc::O_RDWR);
                let mut lock: libc::flock = std::mem::zeroed();
                lock.l_type = libc::F_WRLCK as _;
                lock.l_whence = libc::SEEK_SET as _;
                lock.l_start = 0x4000_0002;
                lock.l_len = 510;
                let asked = fd >= 0 && libc::fcntl(fd, libc::F_GETLK, &mut lock) == 0;
                let unlocked: libc::c_short = libc::F_UNLCK as _;
                libc::_exit(match (asked, lock.l_type == unlocked) {
                    (false, _) => 2,
                    (true, true) => 0,
                    (true, false) => 1,
                })
            }
            child => {
                let mut status = 0;
                assert_eq!(libc::waitpid(child, &mut status, 0), child);
                assert!(libc::WIFEXITED(status));
                match libc::WEXITSTATUS(status) {
                    0 => false,
                    1 => true,
                    other => panic!("the lock probe failed with {other}"),
                }
            }
        }
    }
}

/// t-745: `yard config reload` runs the start checks inside the running
/// `yardd`, and the check of the database opens it for writing and closes
/// that descriptor. POSIX drops every lock a process holds on a file when
/// the process closes any descriptor of it, so a connection of `yardd`'s own
/// loses the SHARED lock that keeps another process out of a WAL store
/// (sqlite.org/howtocorrupt.html, 2.2).
#[test]
fn the_token_checks_migrate_and_write_no_store() {
    let dir = temp_dir("token-checks-read-only");
    let text = testing::full("yard.db")
        .replacen(
            "[hosts.lane-host]\n",
            "[hosts.lane-host]\nworker_token = \"yardd-worker.token\"\n",
            1,
        )
        .replacen(
            "\n[service]\n",
            "\n[service]\nworker_listen = \"127.0.0.1:0\"\n",
            1,
        );
    let config = Config::parse(&text, &dir).unwrap();
    // A database file with no schema: opened as yardd opens it, it would
    // be migrated and written.
    std::fs::create_dir_all(config.database.parent().unwrap()).unwrap();
    drop(rusqlite::Connection::open(&config.database).unwrap());
    let checks = token_checks(&config, None);
    assert!(
        checks.iter().any(|check| check
            .note
            .as_deref()
            .is_some_and(|n| n.contains("cannot check"))),
        "{checks:?}"
    );
    let tables: i64 = rusqlite::Connection::open(&config.database)
        .unwrap()
        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
        .unwrap();
    assert_eq!(tables, 0, "doctor wrote the store");
}

/// Everything a write would change in a store: each schema entry, the
/// `user_version`, and every table's rows.
fn snapshot(path: &Path) -> Vec<String> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    let mut out = vec![format!("user_version {version}")];
    let mut schema = conn
        .prepare("SELECT type, name, sql FROM sqlite_schema ORDER BY name")
        .unwrap();
    let entries: Vec<(String, String, Option<String>)> = schema
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for (kind, name, sql) in entries {
        out.push(format!("{kind} {name} {sql:?}"));
        if kind == "table"
            && !name.starts_with("sqlite_")
            && sql.is_some_and(|s| !s.contains("VIRTUAL"))
        {
            let rows: Vec<String> = conn
                .prepare(&format!("SELECT * FROM \"{name}\""))
                .unwrap()
                .query_map([], |row| {
                    let n = row.as_ref().column_count();
                    Ok((0..n)
                        .map(|i| format!("{:?}", row.get_ref(i).unwrap()))
                        .collect::<Vec<_>>()
                        .join(","))
                })
                .unwrap()
                .map(Result::unwrap)
                .collect();
            out.push(format!("{name}: {rows:?}"));
        }
    }
    out
}

/// Against a live store, one `yardd` has made and holds, the token checks
/// change nothing in it: no schema change, no row (t-745).
#[test]
fn the_token_checks_write_nothing_to_a_live_store() {
    let dir = temp_dir("token-checks-live");
    let text = testing::full("yard.db")
        .replacen(
            "[hosts.lane-host]\n",
            "[hosts.lane-host]\nworker_token = \"yardd-worker.token\"\n",
            1,
        )
        .replacen(
            "\n[service]\n",
            "\n[service]\nworker_listen = \"127.0.0.1:0\"\n",
            1,
        );
    let config = Config::parse(&text, &dir).unwrap();
    let clock: std::sync::Arc<dyn crate::ports::clock::Clock> =
        std::sync::Arc::new(crate::ports::clock::SystemClock);
    let live = crate::store::Store::open_configured(&config, clock).unwrap();
    live.new_post(&crate::store::NewPost {
        sender: crate::store::OWNER.to_string(),
        addressee: Some("coordinator".to_string()),
        kind: crate::store::PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "live".to_string(),
    })
    .unwrap();
    let before = snapshot(&config.database);
    assert!(before.len() > 20, "the snapshot saw a schema: {before:?}");
    let checks = token_checks(&config, None);
    assert!(
        checks.iter().all(|check| check
            .note
            .as_deref()
            .is_none_or(|n| !n.contains("cannot check"))),
        "{checks:?}"
    );
    assert_eq!(snapshot(&config.database), before, "doctor wrote the store");
}

#[test]
fn the_start_checks_leave_a_store_connections_locks_alone() {
    let dir = temp_dir("lock-kept");
    let path = install(&dir);
    let config = Config::load(&path).unwrap();
    let store = crate::store::Store::open(
        &config.database,
        std::sync::Arc::new(crate::ports::clock::SystemClock),
    )
    .unwrap();
    assert!(
        shared_lock_held(&config.database),
        "an open WAL connection holds the SHARED lock"
    );
    let _ = start_checks(&config);
    assert!(
        shared_lock_held(&config.database),
        "start_checks closed a descriptor of the store and dropped the connection's lock"
    );
    drop(store);
    let _ = fs::remove_dir_all(&dir);
}

/// A `worker.toml` another user can read fails doctor, which wants 0640.
#[test]
fn doctor_fails_a_worker_toml_readable_by_others() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("worker-toml-mode");
    let path = install(&dir);
    let worker = dir.join("worker.toml");
    fs::write(&worker, include_str!("../../../worker.example.toml")).unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o644)).unwrap();
    let code = cli([
        "doctor".into(),
        "--config".into(),
        path.into(),
        "--worker-config".into(),
        worker.into(),
    ]);
    assert_eq!(code, 1, "0644 worker.toml should fail doctor");
    let _ = fs::remove_dir_all(&dir);
}

/// The install's `worker.toml`, 0640 root:yard-worker, passes the mode and
/// owner check by stat alone; a wrong owner, group or mode fails.
#[test]
fn the_installs_worker_toml_passes_and_others_fail() {
    assert_eq!(worker_config_problem(0o640, 0, "yard-worker"), Ok(()));
    assert!(worker_config_problem(0o640, 1001, "yard-worker").is_err());
    assert!(worker_config_problem(0o640, 0, "yard-lane").is_err());
    assert!(worker_config_problem(0o644, 0, "yard-worker").is_err());
    assert!(worker_config_problem(0o660, 0, "yard-worker").is_err());
    assert!(worker_config_problem(0o600, 0, "yard-worker").is_err());
    assert!(worker_config_problem(0o400, 0, "yard-worker").is_err());
}

/// Refusal for permission is told from other open failures without needing
/// an unreadable file, so the test holds under root too.
#[test]
fn a_permission_refusal_to_open_is_told_from_other_errors() {
    use std::io::{Error, ErrorKind};
    assert!(refused_to_read(Err(Error::from(
        ErrorKind::PermissionDenied
    ))));
    assert!(!refused_to_read(Err(Error::from(ErrorKind::NotFound))));
    assert!(!refused_to_read(Ok(())));
}

/// A malformed `worker.toml` at 0644 still has its mode failure printed.
/// The sleep and restart notes print, and never change the exit code: the
/// same install exits the same with a note printed as without, and a broken
/// install still exits 1 with its notes printed.
#[test]
fn sleep_notes_print_and_never_change_the_exit_code() {
    let dir = temp_dir("notes-exit");
    let path = install(&dir);
    let args = || -> Vec<std::ffi::OsString> {
        vec!["doctor".into(), "--config".into(), path.clone().into()]
    };
    let note = |_: &Config| vec!["note laptop: stand-in".to_string()];
    let none = |_: &Config| Vec::<String>::new();

    let mut quiet = Vec::new();
    let quiet_code = report(args(), &mut quiet, &open_file, &none);
    let mut noted = Vec::new();
    let noted_code = report(args(), &mut noted, &open_file, &note);
    let noted = String::from_utf8(noted).unwrap();
    assert_eq!(quiet_code, 0, "{quiet:?}");
    assert_eq!(noted_code, quiet_code, "{noted}");
    assert!(noted.contains("\nnote laptop: stand-in\n"), "{noted}");

    fs::remove_file(dir.join("bin/claude")).unwrap();
    let mut broken = Vec::new();
    let broken_code = report(args(), &mut broken, &open_file, &note);
    let broken = String::from_utf8(broken).unwrap();
    assert_eq!(broken_code, 1, "{broken}");
    assert!(broken.contains("note laptop: stand-in\n"), "{broken}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_malformed_worker_toml_still_reports_its_mode() {
    let dir = temp_dir("worker-toml-bad");
    let path = install(&dir);
    let worker = dir.join("worker.toml");
    fs::write(&worker, "not [ toml").unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o644)).unwrap();
    let mut out = Vec::new();
    let code = cli_to(
        [
            "doctor".into(),
            "--config".into(),
            path.into(),
            "--worker-config".into(),
            worker.into(),
        ],
        &mut out,
        &open_file,
    );
    let out = String::from_utf8(out).unwrap();
    assert_eq!(code, 1);
    assert!(out.contains("wants 0640"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

/// A `worker.toml` at 0644 fails, and the failure names the file, the mode it
/// has and the mode it wants.
#[test]
fn a_worker_toml_readable_by_others_names_the_file_and_the_mode_wanted() {
    let dir = temp_dir("worker-toml-names");
    let worker = dir.join("worker.toml");
    fs::write(&worker, include_str!("../../../worker.example.toml")).unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o644)).unwrap();
    let check = worker_config_check(&worker, &open_file);
    let problem = check.problem.expect("0644 should fail");
    assert!(problem.contains(&worker.display().to_string()), "{problem}");
    assert!(problem.contains("mode 0644"), "{problem}");
    assert!(problem.contains("wants 0640"), "{problem}");
    let _ = fs::remove_dir_all(&dir);
}

/// A `worker.toml` this user may not open is neither loaded nor failed: doctor
/// names it unreadable and leaves out the worker token's lines (the worker and
/// runner users, the token directory). The refusal is injected, so the test
/// holds whoever runs it. The same valid file, opened for real, is loaded and
/// prints those lines, which shows the skip is the refusal's doing.
#[test]
fn an_unreadable_worker_toml_is_noted_and_not_loaded() {
    use std::io::{Error, ErrorKind};
    let dir = temp_dir("worker-toml-denied");
    let path = install(&dir);
    let worker = dir.join("worker.toml");
    fs::write(&worker, include_str!("../../../worker.example.toml")).unwrap();
    let args = || -> Vec<std::ffi::OsString> {
        vec![
            "doctor".into(),
            "--config".into(),
            path.clone().into(),
            "--worker-config".into(),
            worker.clone().into(),
        ]
    };
    let deny = |_: &Path| Err(Error::from(ErrorKind::PermissionDenied));
    let mut denied = Vec::new();
    cli_to(args(), &mut denied, &deny);
    let denied = String::from_utf8(denied).unwrap();
    assert!(denied.contains("not readable by this user"), "{denied}");
    assert!(
        denied.contains("runner's cargo lines were not checked"),
        "{denied}"
    );
    assert!(!denied.contains("FAIL worker config:"), "{denied}");
    assert!(!denied.contains("worker and runner users"), "{denied}");
    assert!(!denied.contains("worker token directory"), "{denied}");
    let mut opened = Vec::new();
    cli_to(args(), &mut opened, &open_file);
    let opened = String::from_utf8(opened).unwrap();
    assert!(!opened.contains("not readable by this user"), "{opened}");
    assert!(opened.contains("worker and runner users"), "{opened}");
    assert!(opened.contains("worker token directory"), "{opened}");
    let _ = fs::remove_dir_all(&dir);
}

/// The push key is checked against the running `yardd` (D-1422-1): a key it
/// refused fails with yardd's reason; a loaded one passes; with yardd down, or
/// an older one that does not say, it passes and says it cannot check; with
/// `[console] apns_key_file` unset, push is off and it passes.
#[test]
fn the_push_key_fails_when_yardd_refused_it() {
    let reason = "Push to the app is off: [console] apns_key_file can be read by its group or \
                  others: make it readable by yardd alone (chmod 600)";
    let answer = |off: serde_json::Value, refused: bool| {
        Ok(serde_json::json!({"keys": [], "push": {"off": off, "key_refused": refused}}))
    };
    let refused = push_check(true, &answer(serde_json::json!(reason), true));
    assert_eq!(refused.problem.as_deref(), Some(reason));
    let loaded = push_check(true, &answer(serde_json::Value::Null, false));
    assert!(
        loaded.problem.is_none() && loaded.note.is_none(),
        "{loaded:?}"
    );
    let other = push_check(true, &answer(serde_json::json!("set apns_key_id"), false));
    assert!(other.problem.is_none(), "{other:?}");
    let down = push_check(true, &Err("yardd is not answering".to_string()));
    assert!(down.problem.is_none());
    assert_eq!(
        down.note.as_deref(),
        Some("cannot check: yardd is not answering")
    );
    let older = push_check(true, &Ok(serde_json::json!({"keys": []})));
    assert!(older.problem.is_none());
    assert!(older.note.unwrap().starts_with("cannot check"));
    let unset = push_check(false, &answer(serde_json::json!(reason), true));
    assert!(unset.problem.is_none());
    assert!(unset.note.unwrap().contains("is not set"));
}

/// `yard doctor` against a running `yardd`, from its start to its answer over
/// the socket (D-1422-1): a refused key fails with yardd's reason, whether or
/// not the other settings are set; once the key is fixed or the config
/// reloaded, the next ask says so with no restart. The answer holds neither
/// the key nor its path.
#[test]
fn the_push_key_check_asks_the_running_yardd() {
    use base64::Engine as _;
    const NAME: &str = "[console] apns_key_file";
    let dir = temp_dir("push");
    let path = install(&dir);
    let mut config = Config::load(&path).unwrap();
    config.service.socket = dir.join("yardd.sock");
    let key = dir.join("AuthKey.p8");
    let der = ring::signature::EcdsaKeyPair::generate_pkcs8(
        &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        &ring::rand::SystemRandom::new(),
    )
    .unwrap();
    let secret = base64::engine::general_purpose::STANDARD.encode(der.as_ref());
    let pem = format!("-----BEGIN PRIVATE KEY-----\n{secret}\n-----END PRIVATE KEY-----\n");
    fs::write(&key, pem).unwrap();
    let mode = |mode| fs::set_permissions(&key, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o640);
    let console = config.console.as_mut().unwrap();
    console.apns_key_file = Some(key.clone());
    console.apns_key_id = Some("KEY123".into());
    console.apns_team_id = Some("TEAM456".into());
    console.apns_topic = Some("dev.yard.app".into());

    let clock = std::sync::Arc::new(crate::ports::clock::SystemClock);
    let store = crate::store::Store::open_configured(&config, clock).unwrap();
    let live: crate::config::Live = config.clone().into();
    let mut server = crate::service::reload::tests::server(&live);
    server.request_timeout = Duration::from_secs(30);
    server.response_timeout = Duration::from_secs(30);
    server.shared = crate::service::started(&config, &store, Vec::new()).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&config.service.socket).unwrap();
    std::thread::spawn(move || server.serve(listener));

    let check = |config: &Config| {
        let mut checks = all_checks(config);
        let at = checks.iter().position(|check| check.name == NAME).unwrap();
        checks.swap_remove(at)
    };
    let reason = "Push to the app is off: [console] apns_key_file can be read by its group or \
                  others: make it readable by yardd alone (chmod 600)";
    assert_eq!(check(&config).problem.as_deref(), Some(reason));
    let answer = yardd_status(&config).unwrap().to_string();
    assert!(answer.contains(reason), "{answer}");
    assert!(!answer.contains(&secret), "{answer}");
    assert!(!answer.contains("AuthKey.p8"), "{answer}");

    mode(0o600);
    let loaded = check(&config);
    assert!(
        loaded.problem.is_none() && loaded.note.is_none(),
        "{loaded:?}"
    );

    // Another setting is unset by a reload: the key is still tried.
    config.console.as_mut().unwrap().apns_topic = None;
    live.replace(config.clone(), toml::Table::new());
    let unset = check(&config);
    assert!(unset.problem.is_none(), "{unset:?}");
    assert!(unset.note.unwrap().contains("set apns_topic"));
    mode(0o640);
    assert_eq!(check(&config).problem.as_deref(), Some(reason));

    config.console.as_mut().unwrap().apns_key_file = None;
    live.replace(config.clone(), toml::Table::new());
    let off = check(&config);
    assert!(off.problem.is_none(), "{off:?}");
    assert!(off.note.unwrap().contains("is not set"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_subshells_parentheses_are_not_part_of_its_programs() {
    assert_eq!(programs("(cd app && cargo test)"), ["cd", "cargo"]);
}

#[test]
fn a_subshell_names_the_programs_inside_it_nested_or_not() {
    assert_eq!(
        programs("if a; then (b; if c; then d; fi); fi"),
        ["a", "b", "c", "d"]
    );
    assert_eq!(
        programs("( (cd app && make) && cargo test )"),
        ["cd", "make", "cargo"]
    );
    // A missing program inside a subshell is still named.
    assert_eq!(
        programs("(yard-no-such-program x) && cargo"),
        ["yard-no-such-program", "cargo"]
    );
}

#[test]
fn a_quoted_parenthesis_is_part_of_its_word() {
    assert_eq!(programs("echo \"(\" && cargo"), ["echo", "cargo"]);
    assert_eq!(programs("echo ')' && make"), ["echo", "make"]);
    assert_eq!(programs("\"(\" x"), ["("]);
}

#[test]
fn a_case_is_skipped_through_its_esac_and_its_nested_ones() {
    assert_eq!(
        programs("case $x in (a) cargo;; b|c) make | tee;; esac && yard-x"),
        ["yard-x"]
    );
    assert_eq!(
        programs("case a in x) case b in y) cargo;; esac;; z) make;; esac; ls"),
        ["ls"]
    );
}

#[test]
fn a_substitution_is_unread_and_its_parentheses_match() {
    assert_eq!(programs("echo $(cd x && make) && cargo"), ["echo", "cargo"]);
    assert_eq!(
        programs("echo $(echo $((1+2)) (x)) && cargo"),
        ["echo", "cargo"]
    );
    assert_eq!(programs("echo $(echo \")\") && cargo"), ["echo", "cargo"]);
    // A word that starts with a substitution names no program.
    assert_eq!(programs("$(which x) arg && cargo"), ["cargo"]);
    assert_eq!(programs("X=$(make) cargo test"), ["cargo"]);
    assert_eq!(programs("echo a$(b) \"$(c)\" `d` && e"), ["echo", "e"]);
    assert_eq!(programs("diff <(a) <(b) && cargo"), ["diff", "cargo"]);
    assert_eq!(programs("(( i++ )) && cargo"), ["cargo"]);
}

#[test]
fn a_case_inside_a_substitution_is_skipped_through_its_esac() {
    // The pattern's `)` does not end the substitution, so the body is unread.
    assert_eq!(
        programs("echo $(case x in a) yard-no-such-program;; esac) && echo after"),
        ["echo", "echo"]
    );
}

#[test]
fn a_comment_inside_a_substitution_hides_its_parenthesis() {
    // The `)` in the comment does not close the substitution.
    assert_eq!(
        programs("out=$(printf ok # ) ; yard-doctor-fake\n); printf \"%s\\n\" \"$out\""),
        ["printf"]
    );
}

#[test]
fn a_comment_at_top_level_hides_the_rest_of_its_line() {
    assert_eq!(programs("cargo test # ; yard-x"), ["cargo"]);
    // A `#` inside a word is not a comment.
    assert_eq!(programs("echo a#b ; cargo"), ["echo", "cargo"]);
}

/// Role activations run beside `yardd` whatever the hosts are, so a config
/// with a role and no API address fails with every host on a worker.
#[test]
fn the_doctor_fails_a_worker_only_config_with_a_role_and_no_api_address() {
    let dir = temp_dir("no-api-role");
    let path = install(&dir);
    let text = fs::read_to_string(&path).unwrap();
    let remote = text
        .replacen("[console]\nlisten = \"127.0.0.1:7878\"\n", "", 1)
        .replacen(
            "[hosts.lane-host]\n",
            "[hosts.lane-host]\nworker_token = \"worker.token\"\n",
            1,
        )
        .replacen(
            "\n[service]\n",
            "\n[service]\nworker_listen = \"127.0.0.1:0\"\n",
            1,
        );
    fs::write(&path, format!("{remote}\n[roles.coordinator]\n")).unwrap();
    let config = Config::load(&path).unwrap();
    assert!(!config.runs_in_process());
    assert!(config.job_api_url().is_err());
    let problem = job_api_check(&config).problem;
    assert!(problem.is_some(), "a role cannot start, and doctor passes");

    let listening = "[console]\nlisten = \"127.0.0.1:7878\"\n";
    fs::write(
        &path,
        format!("{remote}\n{listening}\n[roles.coordinator]\n"),
    )
    .unwrap();
    let check = job_api_check(&Config::load(&path).unwrap());
    assert_eq!(check.problem, None);
    assert_eq!(check.note.as_deref(), Some("http://127.0.0.1:7878"));

    fs::write(&path, &remote).unwrap();
    let mut config = Config::load(&path).unwrap();
    // A config with no role cannot load: take them out of the loaded one.
    config.roles = None;
    let check = job_api_check(&config);
    assert_eq!(check.problem, None);
    assert!(check.note.unwrap().starts_with("not applicable"));
    let _ = fs::remove_dir_all(&dir);
}

/// identities.md section 5: yard's App is never given `checks` write or
/// `administration`, whatever else it holds.
#[test]
fn doctor_fails_an_app_granted_checks_write_or_administration() {
    let check = |permission: &str, level: &str| {
        let granted = BTreeMap::from([
            ("statuses".to_string(), "write".to_string()),
            (permission.to_string(), level.to_string()),
        ]);
        grant_check("o/r", "agents", Ok(granted)).problem
    };
    assert_eq!(check("checks", "read"), None);
    for (permission, level) in [
        ("checks", "write"),
        ("administration", "read"),
        ("administration", "write"),
    ] {
        let problem = check(permission, level).unwrap();
        assert!(
            problem.contains(&format!("{permission} {level}")),
            "{problem}"
        );
    }
    let unread = grant_check("o/r", "agents", Err("no answer".to_string()));
    assert_eq!(unread.problem, None);
    assert_eq!(unread.note.as_deref(), Some("cannot check: no answer"));
}

/// The same through `yard doctor`'s whole list, against a `yardd` answering
/// on its socket.
#[test]
fn doctor_reports_a_forbidden_grant_from_yardds_answer() {
    use crate::conductor::ConductorError;

    /// Lanes that read each App's grant and nothing else.
    struct Granted;
    impl crate::service::Lanes for Granted {
        fn pass(
            &self,
            _: crate::types::TicketId,
            _: &crate::service::Shared,
        ) -> Result<crate::conductor::Report, ConductorError> {
            unreachable!("no pass")
        }
        fn main_ci(&self, _: &str) -> Result<crate::ports::github::BaseCi, ConductorError> {
            unreachable!("no main")
        }
        fn adopt(
            &self,
            _: crate::types::TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption")
        }
        fn installation_grants(&self, _: &str) -> Result<crate::service::Grants, ConductorError> {
            let one = |name: &str| Ok(BTreeMap::from([(name.to_string(), "write".to_string())]));
            Ok(BTreeMap::from([
                ("agents".to_string(), one("checks")),
                ("reviewer".to_string(), one("administration")),
            ]))
        }
    }

    let dir = temp_dir("grants");
    let mut config = Config::load(&install(&dir)).unwrap();
    config.service.socket = dir.join("yardd.sock");
    let live: crate::config::Live = config.clone().into();
    let mut server = crate::service::reload::tests::server(&live);
    server.lanes = std::sync::Arc::new(Granted);
    server.request_timeout = Duration::from_secs(30);
    server.response_timeout = Duration::from_secs(30);
    let listener = std::os::unix::net::UnixListener::bind(&config.service.socket).unwrap();
    std::thread::spawn(move || server.serve(listener));

    let checks = all_checks(&config);
    for (app, held) in [
        ("agents", "checks write"),
        ("reviewer", "administration write"),
    ] {
        let name = format!("example/widgets {app} App's grant");
        let check = checks.iter().find(|check| check.name == name).unwrap();
        let problem = check.problem.as_deref().unwrap_or_default();
        assert!(problem.contains(held), "{check:?}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn doctor_fails_one_app_with_a_repo_until_review_trust_is_on() {
    let dir = temp_dir("one-app");
    let mut config = Config::load(&install(&dir)).unwrap();
    config.database = dir.join("trust.db");
    assert!(one_app_check(&config).is_none());
    config.github.as_mut().unwrap().reviewer = None;
    // No store yet: trust was never turned on.
    let problem = one_app_check(&config).unwrap().problem.unwrap();
    assert!(problem.contains("yard review trust-on"), "{problem}");
    let clock = std::sync::Arc::new(crate::ports::clock::SystemClock);
    let store = crate::store::Store::open_configured(&config, clock).unwrap();
    assert!(one_app_check(&config).unwrap().problem.is_some());
    store.trust_reviews("admin").unwrap();
    let on = one_app_check(&config).unwrap();
    assert_eq!((on.problem, on.note), (None, None));
}
