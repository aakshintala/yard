//! `scripts/repo-checks.sh`, the checks of the repo's files as a whole (t-582):
//! it passes on this tree, so main's full suite covers it and the two cannot
//! drift, and a break seeded in each text check fails, naming the file and
//! line. The hermetic lint it runs is `scripts/hermetic.sh`, perl only. The
//! features check runs `cargo tree`; here, on this tree, `true` stands in.

use crate::hermetic;

use std::path::{Path, PathBuf};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// The script run from `root` on `checks` (all when empty), with the lint
/// binary this test built. `true` stands in for the features check's cargo.
fn script(root: &Path, checks: &[&str]) -> (bool, String) {
    let output = hermetic::command("sh")
        .arg(Path::new(CRATE).join("scripts/repo-checks.sh"))
        .args(checks)
        .current_dir(root)
        .env("CARGO", "true")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

#[test]
fn every_check_passes_on_this_tree() {
    let root = Path::new(CRATE).parent().unwrap();
    let (passed, text) = script(root, &[]);
    assert!(passed, "{text}");
    for check in [
        "merge-check",
        "leak-scan",
        "deploy",
        "release",
        "briefs",
        "fixtures",
        "hermetic",
        "features",
        "toolchain",
    ] {
        assert!(
            text.contains(&format!("repo-checks.sh: {check}: ok, ")),
            "{text}"
        );
    }
}

/// The release guard's mutation tests run with the rest of the repo checks.
#[test]
fn release_workflow_guard_tests_pass() {
    let output = hermetic::command("python3")
        .args([
            "-B",
            "-m",
            "unittest",
            "discover",
            "-s",
            "scripts",
            "-p",
            "test_release_workflow.py",
        ])
        .current_dir(CRATE)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The released-step guard's tests cover the release history in CI.
#[test]
fn released_step_guard_tests_pass() {
    let output = hermetic::command("python3")
        .args(["-B", "scripts/test_released_steps.py"])
        .current_dir(CRATE)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The scripts that prepare a rented lane host, which is always Linux, with
/// fake system commands and a temporary folder for `/` (t-3409).
#[cfg(target_os = "linux")]
#[test]
fn rented_setup_script_tests_pass() {
    let output = hermetic::command("python3")
        .args([
            "-B",
            "-m",
            "unittest",
            "discover",
            "-s",
            "deploy",
            "-p",
            "test_rented_setup.py",
        ])
        .current_dir(CRATE)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The update helper's installer, units and plists, on both platforms, with
/// fake system commands and a temporary folder for `/` (t-1358). The Python
/// discovery guard checks that these parts cover every discovered case.
macro_rules! update_helper_tests {
    ($(($name:ident, $part:literal)),+ $(,)?) => {
        const UPDATE_HELPER_PARTS: &[&str] = &[$($part),+];
        $(
        #[test]
        fn $name() {
            let output = hermetic::command("python3")
                .args([
                    "-B", "-m", "unittest", "discover", "-s", "deploy",
                    "-p", "test_yard_update_setup.py",
                ])
                .env("YARD_UPDATE_TEST_PART", $part)
                .env("YARD_UPDATE_TEST_PARTS", UPDATE_HELPER_PARTS.join(","))
                .current_dir(CRATE)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        )+
    };
}
update_helper_tests!(
    (update_helper_setup_part_00, "0"),
    (update_helper_setup_part_01, "1"),
    (update_helper_setup_part_02, "2"),
    (update_helper_setup_part_03, "3"),
    (update_helper_setup_part_04, "4"),
    (update_helper_setup_part_05, "5"),
    (update_helper_setup_part_06, "6"),
    (update_helper_setup_part_07, "7"),
);

/// `yard-setup`, with fake system commands and a temporary folder for `/`
/// (t-2047).
macro_rules! yard_setup_tests {
    ($(($name:ident, $part:literal)),+ $(,)?) => {
        const YARD_SETUP_PARTS: &[&str] = &[$($part),+];
        $(
        #[test]
        fn $name() {
            let output = hermetic::command("python3")
                .args([
                    "-B", "-m", "unittest", "discover", "-s", "deploy/setup",
                    "-p", "test_yard_setup.py",
                ])
                .env("YARD_SETUP_TEST_PART", $part)
                .env("YARD_SETUP_TEST_PARTS", YARD_SETUP_PARTS.join(","))
                .current_dir(CRATE)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    )+};
}
yard_setup_tests!(
    (yard_setup_part_00, "0"),
    (yard_setup_part_01, "1"),
    (yard_setup_part_02, "2"),
    (yard_setup_part_03, "3"),
    (yard_setup_part_04, "4"),
    (yard_setup_part_05, "5"),
    (yard_setup_part_06, "6"),
    (yard_setup_part_07, "7"),
    (yard_setup_part_08, "8"),
    (yard_setup_part_09, "9"),
    (yard_setup_part_10, "10"),
    (yard_setup_part_11, "11"),
    (yard_setup_part_12, "12"),
    (yard_setup_part_13, "13"),
    (yard_setup_part_14, "14"),
    (yard_setup_part_15, "15"),
    (yard_setup_part_16, "16"),
    (yard_setup_part_17, "17"),
    (yard_setup_part_18, "18"),
    (yard_setup_part_19, "19"),
    (yard_setup_part_20, "20"),
    (yard_setup_part_21, "21"),
    (yard_setup_part_22, "22"),
    (yard_setup_part_23, "23"),
);

/// The macOS release uses the supported arm64 runner image.
#[test]
fn release_macos_uses_macos_latest() {
    let workflow =
        std::fs::read_to_string(Path::new(CRATE).join("../.github/workflows/yard.yml")).unwrap();
    assert!(workflow.contains(
        "  release-macos:\n    if: github.event_name == 'push' && github.ref == 'refs/heads/main'\n    runs-on: macos-latest\n"
    ));
}

/// The macOS suite now takes 27 to 35 minutes on main, and a cancelled job
/// gives no verdict (t-1538).
#[test]
fn check_macos_job_has_50_minutes() {
    let workflow =
        std::fs::read_to_string(Path::new(CRATE).join("../.github/workflows/yard-macos.yml"))
            .unwrap();
    let job = workflow.split("\n  check-macos:\n").nth(1).unwrap();
    let limit = job
        .lines()
        .find(|line| line.contains("timeout-minutes:"))
        .unwrap();
    assert_eq!(limit.trim(), "timeout-minutes: 50");
}

/// The files the text checks read, as paths under `yard/`.
const READ: &[&str] = &[
    "deploy/INSTALL.md",
    "deploy/systemd/yardd.service",
    "deploy/systemd/yardd.service.d/socket-group.conf",
    "deploy/systemd/yard-worker.service",
    "deploy/systemd/yard-runner.service",
    "deploy/systemd/yard-lanes.slice",
    "deploy/systemd/yard-review-worker.service",
    "deploy/systemd/yard-review-runner.service",
    "deploy/launchd/dev.yard.runner.plist",
    "deploy/launchd/dev.yard.worker.plist",
    "deploy/launchd/dev.yard.update.plist",
    "deploy/systemd/yard-update-gate.conf",
    "deploy/systemd/yard-update-boot.service",
    "deploy/systemd/yard-update.path",
    "deploy/systemd/yard-update.service",
    "briefs/activation.md",
    "briefs/guides.md",
    "briefs/build.md",
    "briefs/fix.md",
    "briefs/merge.md",
    "briefs/questions.md",
    "briefs/questions-task.md",
    "briefs/verify.md",
    "briefs/status.md",
    "briefs/standup.md",
    "docs/design/descriptions.md",
    "src/ports/github/live/tests/replay.rs",
];

/// A copy of what the text checks read, under a scratch root outside any
/// clone. Removed on drop.
struct Tree(PathBuf);

impl Tree {
    fn new(name: &str) -> Tree {
        let root = hermetic::temp_path(&format!("repo-checks-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("yard/scripts")).unwrap();
        let mut files: Vec<String> = READ.iter().map(|f| f.to_string()).collect();
        for entry in std::fs::read_dir(Path::new(CRATE).join("tests/fixtures/github")).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            files.push(format!("tests/fixtures/github/{name}"));
        }
        for file in files {
            let to = root.join("yard").join(&file);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(Path::new(CRATE).join(&file), to).unwrap();
        }
        Tree(root)
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.0.join("yard").join(file)).unwrap()
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.0.join("yard").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One break: in `file`, `from` becomes `to` (every one of it); with `from`
/// empty, `file` is written as `to`. The failure names `file` and the line
/// of the seeded file's first line holding `anchor`, line 1 with none.
struct Seed {
    check: &'static str,
    file: &'static str,
    from: &'static str,
    to: String,
    anchor: Option<&'static str>,
}

fn seed(
    check: &'static str,
    file: &'static str,
    from: &'static str,
    to: &str,
    anchor: Option<&'static str>,
) -> Seed {
    Seed {
        check,
        file,
        from,
        to: to.to_string(),
        anchor,
    }
}

/// A break for each ported test: each `tests/unit_file.rs` test but the
/// Mac's install one, `tests/service.rs`'s KillMode
/// one, the brief phrase tests of `ports::job_runner::live::tests`, the
/// activation preamble's and `every_fixture_is_replayed`.
fn seeds() -> Vec<Seed> {
    vec![
        // an_oom_kill_of_one_job_does_not_stop_yardd
        seed(
            "deploy",
            "deploy/systemd/yardd.service",
            "OOMPolicy=continue",
            "OOMPolicy=stop",
            Some("[Service]"),
        ),
        // the_unit_leaves_job_supervisors_running_when_yardd_stops
        seed(
            "deploy",
            "deploy/systemd/yardd.service",
            "KillMode=process",
            "KillMode=control-group",
            Some("KillMode=control-group"),
        ),
        // yardd_runs_as_yard_and_loads_both_app_keys_as_credentials
        seed(
            "deploy",
            "deploy/systemd/yardd.service",
            "LoadCredential=reviewer.pem:",
            "LoadCredential=other.pem:",
            Some("[Service]"),
        ),
        // yardd_starts_with_an_empty_credentials_folder
        seed(
            "deploy",
            "deploy/systemd/yardd.service",
            "SetCredential=agents.pem:not-connected",
            "SetCredential=agents.pem:",
            Some("[Service]"),
        ),
        seed(
            "deploy",
            "deploy/systemd/yardd.service",
            "SetCredential=reviewer.pem:not-connected",
            "# no reviewer default",
            Some("[Service]"),
        ),
        // the_upgrade_steps_install_the_unit_and_reload_systemd
        seed(
            "deploy",
            "deploy/INSTALL.md",
            "systemctl daemon-reload",
            "systemctl reload",
            Some("## Upgrade"),
        ),
        // the_upgrade_creates_the_briefs_directory_before_it_copies_into_it
        seed(
            "deploy",
            "deploy/INSTALL.md",
            "\n## Upgrade\n",
            "\n## Upgrade\nseeded: cp briefs/*.md /usr/local/share/yard/briefs/\n",
            Some("seeded: cp"),
        ),
        // the_upgrade_fixes_the_briefs_path_before_it_starts_yardd
        seed(
            "deploy",
            "deploy/INSTALL.md",
            "sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard doctor",
            "yard doctor",
            Some("## Upgrade"),
        ),
        // the_worker_unit_requires_the_runner_and_starts_after_it
        seed(
            "deploy",
            "deploy/systemd/yard-worker.service",
            "Requires=yard-runner.service",
            "Requires=other.service",
            Some("[Unit]"),
        ),
        // the_runner_unit_runs_confined_as_the_lane_user_in_the_lanes_slice
        seed(
            "deploy",
            "deploy/systemd/yard-runner.service",
            "Slice=yard-lanes.slice",
            "Slice=system.slice",
            Some("[Service]"),
        ),
        seed(
            "deploy",
            "deploy/systemd/yard-lanes.slice",
            "CPUWeight=50",
            "CPUWeight=100",
            Some("[Slice]"),
        ),
        // the_install_steps_set_up_the_worker_and_the_runner
        seed(
            "deploy",
            "deploy/INSTALL.md",
            "loginctl enable-linger yard-lane",
            "loginctl enable-linger nobody",
            None,
        ),
        // yardd_the_worker_and_the_runner_are_in_the_socket_group
        seed(
            "deploy",
            "deploy/systemd/yardd.service.d/socket-group.conf",
            "SupplementaryGroups=yard-clients",
            "SupplementaryGroups=other",
            Some("[Service]"),
        ),
        seed(
            "deploy",
            "deploy/systemd/yard-runner.service",
            "[Service]\n",
            "[Service]\nEnvironment=YARD_TOKEN=x\n",
            Some("YARD_TOKEN"),
        ),
        // the_install_keeps_jobs_off_yardds_user_and_checks_the_paths
        seed(
            "deploy",
            "deploy/INSTALL.md",
            "groupadd --system yard-clients",
            "groupadd yard-clients",
            None,
        ),
        // the_move_off_yardds_user_orders_the_group_before_the_units_and_voids_old_tokens
        seed(
            "deploy",
            "deploy/INSTALL.md",
            "### Moving an install off `yardd`'s user\n",
            "### Moving an install off `yardd`'s user\nthen let lanes run\n",
            Some("then let lanes run"),
        ),
        // the_review_worker_and_its_runner_run_as_their_own_users
        seed(
            "deploy",
            "deploy/systemd/yard-review-runner.service",
            "User=yard-review-run",
            "User=root",
            Some("[Service]"),
        ),
        // The Mac's runner runs as the lane user and its plist names no
        // secret (t-1254); a missing line fails at line 1.
        seed(
            "deploy",
            "deploy/launchd/dev.yard.runner.plist",
            "<string>yard-lane</string>",
            "<string>root</string>",
            None,
        ),
        seed(
            "deploy",
            "deploy/launchd/dev.yard.runner.plist",
            "<key>EnvironmentVariables</key>",
            "<key>YARD_TOKEN</key><string>x</string><key>EnvironmentVariables</key>",
            Some("YARD_TOKEN"),
        ),
        seed(
            "deploy",
            "deploy/launchd/dev.yard.worker.plist",
            "<string>/etc/yard/worker.toml</string>",
            "<string>/tmp/worker.toml</string>",
            None,
        ),
        // The services ask the update helper's gate, and nothing they start
        // starts the boot repair (D-1358-1).
        seed(
            "deploy",
            "deploy/launchd/dev.yard.worker.plist",
            "yard-update --gate",
            "yard-update",
            None,
        ),
        seed(
            "deploy",
            "deploy/systemd/yard-update-gate.conf",
            "After=yard-update-boot.service",
            "After=yard-update-boot.service\nRequires=yard-update-boot.service",
            Some("Requires=yard-update-boot"),
        ),
        // the_fix_and_verify_briefs_treat_a_spec_gap_finding_as_undecided
        seed("briefs", "briefs/verify.md", "`spec_gap`", "spec gap", None),
        // the_build_brief_ends_through_the_tool
        seed(
            "briefs",
            "briefs/build.md",
            "`yard job end <outcome> --form <file>`",
            "`yard job end`",
            None,
        ),
        // the_build_and_fix_briefs_ask_for_only_the_changed_code_s_tests
        seed(
            "briefs",
            "briefs/fix.md",
            "Run only the tests for the code you changed",
            "Run the tests",
            None,
        ),
        // the_merge_brief_is_short_and_names_main_and_the_files
        seed(
            "briefs",
            "briefs/merge.md",
            "
## How to end",
            &format!(
                "
{}

## How to end",
                "word ".repeat(150)
            ),
            None,
        ),
        // the_build_fix_and_merge_briefs_name_yard_slot_run
        seed(
            "briefs",
            "briefs/merge.md",
            "`yard slot run --",
            "`yard run --",
            None,
        ),
        // the_question_briefs_carry_the_description_check_word_for_word
        seed(
            "briefs",
            "docs/design/descriptions.md",
            "> Does the ticket say",
            "> Does the ticket really say",
            None,
        ),
        // the_fix_brief_asks_an_already_fixed_answer_to_quote_the_verify_s_why
        seed(
            "briefs",
            "briefs/fix.md",
            "recorded as a smell",
            "recorded",
            None,
        ),
        // the_activation_preamble_says_when_to_post_quiet_and_what_a_reply_must_ask
        seed(
            "briefs",
            "briefs/guides.md",
            "Do not acknowledge,",
            "Never acknowledge,",
            Some("Never acknowledge,"),
        ),
        // every_fixture_is_replayed
        seed(
            "fixtures",
            "tests/fixtures/github/never_replayed.json",
            "",
            "{}\n",
            None,
        ),
    ]
}

#[test]
fn a_break_in_each_text_check_fails_naming_the_file_and_line() {
    let tree = Tree::new("seeds");
    let (passed, text) = script(&tree.0, &["deploy", "briefs", "fixtures"]);
    assert!(passed, "the unbroken copy fails: {text}");
    let mut missed = Vec::new();
    for seed in seeds() {
        let original = (!seed.from.is_empty()).then(|| tree.read(seed.file));
        let seeded = match &original {
            Some(text) => {
                assert!(
                    text.contains(seed.from),
                    "{}: no {:?}",
                    seed.file,
                    seed.from
                );
                text.replace(seed.from, &seed.to)
            }
            None => seed.to.clone(),
        };
        tree.write(seed.file, &seeded);
        let line = seed.anchor.map_or(1, |anchor| {
            1 + seeded
                .lines()
                .position(|l| l.contains(anchor))
                .unwrap_or_else(|| panic!("{}: no {anchor:?}", seed.file))
        });
        let named = format!("yard/{}:{line}: ", seed.file);
        let (passed, text) = script(&tree.0, &[seed.check]);
        if passed || !text.contains(&named) {
            missed.push(format!(
                "{} {:?} -> {:?}: wanted {named}\n{text}",
                seed.file, seed.from, seed.to
            ));
        }
        match original {
            Some(text) => tree.write(seed.file, &text),
            None => std::fs::remove_file(tree.0.join("yard").join(seed.file)).unwrap(),
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n\n"));
}

/// The lint the script runs fails on test code that reads the host, naming
/// the file from the root and its line.
#[test]
fn a_host_read_in_test_code_fails_the_lint_naming_the_file_and_line() {
    let tree = Tree::new("lint");
    tree.write(
        "scripts/hermetic.sh",
        &std::fs::read_to_string(Path::new(CRATE).join("scripts/hermetic.sh")).unwrap(),
    );
    // hermetic.sh reads the workspace members from the root's Cargo.toml.
    tree.write("Cargo.toml", "[workspace]\nmembers = [\".\"]\n");
    for attribute in [
        "#[cfg(test)]",
        "#[cfg(any(test, feature = \"test-support\"))]",
    ] {
        tree.write(
            "src/lib.rs",
            &format!(
                "{attribute}\nmod tests {{\n    fn t() {{ std::env::var(\"YARD_TOKEN\"); }}\n}}\n"
            ),
        );
        let (passed, text) = script(&tree.0, &["hermetic"]);
        assert!(!passed, "{text}");
        assert!(text.contains("yard/src/lib.rs:3: `env::var`"), "{text}");
    }
}

/// A check the script does not have is a usage error, and runs nothing.
#[test]
fn an_unknown_check_is_refused() {
    let tree = Tree::new("unknown");
    let output = hermetic::command("sh")
        .arg(Path::new(CRATE).join("scripts/repo-checks.sh"))
        .arg("no-such-check")
        .current_dir(&tree.0)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no check no-such-check"));
}

/// yard and the app name one Rust version: two versions fail the check, naming
/// both, and so does a file that names none (t-1384).
#[test]
fn two_rust_versions_fail_the_toolchain_check() {
    let tree = Tree::new("toolchain");
    let pin = |channel: &str| format!("[toolchain]\nchannel = \"{channel}\"\n");
    tree.write("rust-toolchain.toml", &pin("1.99.1"));
    let app = tree.0.join("app");
    std::fs::create_dir_all(&app).unwrap();
    let app_pin = app.join("rust-toolchain.toml");
    std::fs::write(&app_pin, pin("1.99.1")).unwrap();
    let (passed, text) = script(&tree.0, &["toolchain"]);
    assert!(passed, "{text}");
    std::fs::write(&app_pin, pin("1.100.0")).unwrap();
    let (passed, text) = script(&tree.0, &["toolchain"]);
    assert!(!passed, "{text}");
    assert!(
        text.contains("yard/rust-toolchain.toml:1: channel is [1.99.1]")
            && text.contains("is [1.100.0]"),
        "{text}"
    );
    tree.write("rust-toolchain.toml", "[toolchain]\n");
    std::fs::write(&app_pin, "[toolchain]\n").unwrap();
    let (passed, text) = script(&tree.0, &["toolchain"]);
    assert!(!passed, "{text}");
}

/// With every fixture gone the fixtures check fails, naming the directory:
/// an empty list is not a pass.
#[test]
fn no_fixtures_fails_the_fixtures_check() {
    let tree = Tree::new("no-fixtures");
    std::fs::remove_dir_all(tree.0.join("yard/tests/fixtures/github")).unwrap();
    let (passed, text) = script(&tree.0, &["fixtures"]);
    assert!(!passed, "{text}");
    assert!(
        text.contains("yard/tests/fixtures/github:1: no fixtures"),
        "{text}"
    );
}

/// A recorded stream that holds a marker fails the leak scan, naming the file
/// and the pattern and never the text; a clean one passes.
#[test]
fn a_leaked_marker_in_a_stream_fails_the_leak_scan() {
    let tree = Tree::new("leak");
    tree.write("harness/tests/streams/clean.jsonl", "{}\n");
    let (passed, text) = script(&tree.0, &["leak-scan"]);
    assert!(passed, "{text}");
    tree.write(
        "harness/tests/streams/dirty.jsonl",
        "{\"a\":\"QuotaBar\"}\n",
    );
    let (passed, text) = script(&tree.0, &["leak-scan"]);
    assert!(!passed, "{text}");
    assert!(
        text.contains("yard/harness/tests/streams/dirty.jsonl: marker:QuotaBar"),
        "{text}"
    );
    assert!(!text.contains("clean.jsonl:"), "{text}");
}

/// Two migrations at one version fail the merge check, naming both files.
#[test]
fn two_migrations_at_one_version_fail_the_merge_check() {
    let tree = Tree::new("migrations");
    tree.write(
        "scripts/merge-check.sh",
        &std::fs::read_to_string(Path::new(CRATE).join("scripts/merge-check.sh")).unwrap(),
    );
    tree.write(
        "store/src/store/migration_checks.rs",
        "const SHARED_VERSIONS: &[(&str, &[&str], &str)] = &[\n];\n",
    );
    tree.write(
        "scripts/released-steps.py",
        &std::fs::read_to_string(Path::new(CRATE).join("scripts/released-steps.py")).unwrap(),
    );
    tree.write("store/src/store/migrations/released.txt", "# released\n");
    tree.write("store/src/store/migrations/202601010000_a.sql", "-- a\n");
    let (passed, text) = script(&tree.0, &["merge-check"]);
    assert!(passed, "{text}");
    tree.write("store/src/store/migrations/202601010000_b.sql", "-- b\n");
    let (passed, text) = script(&tree.0, &["merge-check"]);
    assert!(!passed, "{text}");
    assert!(text.contains("migration version 202601010000"), "{text}");
    assert!(text.contains("202601010000_a.sql"), "{text}");
    assert!(text.contains("202601010000_b.sql"), "{text}");
}

/// A dev-dependency that turns on a feature of a package the normal build
/// also uses fails the features check, naming the package; the same feature
/// turned on in [dependencies] too passes (t-851). The cargo is the one that
/// built this test, with its rustc beside it.
#[test]
fn a_dev_dependency_that_adds_a_feature_fails_the_features_check() {
    let tree = Tree::new("features");
    tree.write(
        "shared/Cargo.toml",
        "[package]\nname = \"shared\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
         [features]\nextra = []\n",
    );
    tree.write("shared/src/lib.rs", "");
    tree.write("src/lib.rs", "");
    let manifest = |normal: &str| {
        format!(
            "[package]\nname = \"top\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [workspace]\nmembers = [\".\", \"shared\"]\n\n\
             [dependencies]\nshared = {{ path = \"shared\"{normal} }}\n\n\
             [dev-dependencies]\nshared = {{ path = \"shared\", features = [\"extra\"] }}\n"
        )
    };
    let cargo = Path::new(env!("CARGO"));
    let run = || {
        let output = hermetic::command("sh")
            .arg(Path::new(CRATE).join("scripts/repo-checks.sh"))
            .arg("features")
            .current_dir(&tree.0)
            .env("CARGO", cargo)
            .env("RUSTC", cargo.with_file_name("rustc"))
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.success(), text)
    };
    tree.write("Cargo.toml", &manifest(""));
    let (passed, text) = run();
    assert!(!passed, "{text}");
    assert!(
        text.contains("yard/Cargo.toml:1: shared v0.1.0 (") && text.contains("are [extra]"),
        "{text}"
    );
    tree.write("Cargo.toml", &manifest(", features = [\"extra\"]"));
    let (passed, text) = run();
    assert!(passed, "{text}");
    assert!(text.contains("repo-checks.sh: features: ok, "), "{text}");
}

/// The features check compares the normal graph and the build graph apart
/// (a build-dependency's row cannot hide a dev-dependency's change to the
/// normal one) and for every target (a dev-dependency only another platform
/// takes still counts) (t-851).
#[test]
fn the_features_check_sees_a_masked_or_other_platform_change() {
    let cargo = Path::new(env!("CARGO"));
    let check = |name: &str, manifest: &str| {
        let tree = Tree::new(name);
        tree.write(
            "shared/Cargo.toml",
            "[package]\nname = \"shared\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [features]\nbase = []\nextra = []\n",
        );
        tree.write("shared/src/lib.rs", "");
        tree.write("src/lib.rs", "");
        tree.write("build.rs", "fn main() {}\n");
        tree.write("Cargo.toml", manifest);
        let output = hermetic::command("sh")
            .arg(Path::new(CRATE).join("scripts/repo-checks.sh"))
            .arg("features")
            .current_dir(&tree.0)
            .env("CARGO", cargo)
            .env("RUSTC", cargo.with_file_name("rustc"))
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.success(), text)
    };
    let head = "[package]\nname = \"top\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
                [workspace]\nmembers = [\".\", \"shared\"]\n\n";
    let shared =
        |features: &str| format!("shared = {{ path = \"shared\", features = [{features}] }}\n");
    // The build-dependency already has `base,extra`; the normal one has `base`.
    let masked = format!(
        "{head}[dependencies]\n{}\n[build-dependencies]\n{}\n[dev-dependencies]\n{}",
        shared("\"base\""),
        shared("\"base\", \"extra\""),
        shared("\"extra\"")
    );
    let (passed, text) = check("features-masked", &masked);
    assert!(!passed, "{text}");
    assert!(
        text.contains("shared v0.1.0 (") && text.contains("not as the normal build"),
        "{text}"
    );
    // A dev-dependency only a platform other than this one takes.
    let other = if cfg!(target_os = "linux") {
        "macos"
    } else {
        "linux"
    };
    let platform = format!(
        "{head}[dependencies]\n{}\n[target.'cfg(target_os = \"{other}\")'.dev-dependencies]\n{}",
        shared("\"base\""),
        shared("\"extra\"")
    );
    let (passed, text) = check("features-platform", &platform);
    assert!(!passed, "{text}");
    assert!(text.contains("shared v0.1.0 ("), "{text}");
}

/// The tool that splits and reflows `docs/` loses no words (t-3132).
#[test]
fn split_docs_tests_pass() {
    let output = hermetic::command("python3")
        .args(["-B", "scripts/test_split_docs.py"])
        .current_dir(CRATE)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
