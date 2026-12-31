//! `scripts/check-select.sh`, which chooses the local check's tests from the
//! paths a change touches, and `scripts/local-check.sh`, which runs what it
//! chose (ci-throughput.md section 4, t-861). Both are given paths in place of
//! the diff, so no git or base is needed; the check runs `--dry-run`.

use crate::hermetic;

use std::path::Path;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// What `script` (under `scripts/`) printed for `paths`, with `env` set.
fn run(script: &str, args: &[&str], env: &[(&str, &str)]) -> String {
    let mut command = hermetic::command("bash");
    command
        .arg(Path::new(CRATE).join("scripts").join(script))
        .args(args);
    for (key, value) in env {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    text
}

/// check-select.sh's lines for `paths`.
fn chosen(paths: &[&str]) -> Vec<String> {
    run("check-select.sh", paths, &[])
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn a_module_maps_to_its_lib_tests_and_its_test_binary() {
    assert_eq!(
        chosen(&["yard/src/conductor/drive/checks.rs"]),
        ["lib base_branch::", "lib conductor::"]
    );
    assert_eq!(
        chosen(&["yard/src/ports/git/mod.rs", "yard/src/worker/runner.rs"]),
        ["lib base_branch::", "lib ports::", "lib worker::"]
    );
    assert_eq!(
        chosen(&[
            "yard/tests/end_to_end/receipts.rs",
            "yard/tests/job_end/fix_resume.rs"
        ]),
        ["test end_to_end", "test job_end"]
    );
    assert_eq!(chosen(&["yard/harness/src/lib.rs"]), ["harness"]);
    assert_eq!(
        chosen(&["yard/store/src/store/commitments.rs"]),
        [
            "lib base_branch::",
            "lib store::",
            "lib store_integration::"
        ]
    );
}

#[test]
fn a_path_it_cannot_map_selects_every_test() {
    for path in [
        "yard/Cargo.toml",
        "yard/src/lib.rs",
        "yard/src/testing/hermetic.rs",
        "yard/src/no_such_module.rs",
        "yard/src/no_such_module/mod.rs",
        "yard/briefs/build.md",
        "yard/scripts/no-such-script.sh",
        "Makefile",
    ] {
        assert!(chosen(&[path]).contains(&"all".to_string()), "{path}");
    }
    assert_eq!(
        run(
            "check-select.sh",
            &["yard/src/conductor/mod.rs"],
            &[("CHECK_SCOPE", "all")]
        ),
        "all\n"
    );
}

/// t-1590: `base_branch`'s scan reads both source trees, so a change in
/// either chooses it beside the module's own tests.
#[test]
fn a_source_change_also_chooses_the_literal_main_scan() {
    let lines = chosen(&["yard/store/src/store/commitments.rs"]);
    for line in [
        "lib base_branch::",
        "lib store::",
        "lib store_integration::",
    ] {
        assert!(lines.contains(&line.to_string()), "{line}: {lines:?}");
    }
}

/// t-1590: a path outside the two scanned source trees does not choose it.
#[test]
fn a_path_outside_src_does_not_choose_the_literal_main_scan() {
    let lines = chosen(&["yard/eval/x"]);
    assert!(
        !lines.contains(&"lib base_branch::".to_string()),
        "{lines:?}"
    );
}

#[test]
fn docs_and_lists_choose_nothing() {
    for path in [
        "yard/docs/design/pipeline.md",
        "README.md",
        "yard/AGENTS.md",
        "yard/scripts/quarantine/yard/a::tests::b",
        "yard/scripts/quarantine/README",
    ] {
        assert!(chosen(&[path]).is_empty(), "{path}");
    }
}

#[test]
fn gated_parts_follow_their_paths() {
    assert_eq!(chosen(&["yard/build.rs"]), ["build-script"]);
    assert_eq!(
        chosen(&["yard/tests/build_version.rs"]),
        ["build-script", "test build_version"]
    );
    assert_eq!(
        chosen(&["yard/src/service/routes.rs"]),
        [
            "app-live",
            "lib base_branch::",
            "lib service::",
            "test console_contract",
            "test service"
        ]
    );
    assert!(chosen(&["yard/src/types.rs"]).contains(&"app-live".to_string()));
    assert_eq!(
        chosen(&["yard/values/src/values/ids.rs"]),
        // The workspace-wide fallback includes the moved yard-values tests.
        ["all", "app-live"]
    );
    assert_eq!(
        chosen(&["yard/console/enrol.js"]),
        ["console", "lib service::", "test console_contract"]
    );
    for path in [
        "yard/docs/design/console-api.md",
        "yard/docs/design/app.md",
        "yard/docs/design/console-api/read-board.md",
        "yard/docs/design/app/toolkit.md",
    ] {
        assert_eq!(chosen(&[path]), ["console"], "{path}");
    }
    assert_eq!(chosen(&["yard/eval/measure.py"]), ["eval"]);
    for path in [
        "yard/deploy/yard-update.py",
        "yard/deploy/setup/test_yard_setup.py",
        "yard/deploy/INSTALL.md",
    ] {
        assert_eq!(chosen(&[path]), ["deploy"], "{path}");
    }
    assert_eq!(chosen(&["app/src/main.rs"]), ["app"]);
    assert_eq!(
        chosen(&["yard/scripts/merge-check.sh"]),
        ["test merge_check_script"]
    );
    assert_eq!(
        chosen(&["yard/scripts/local-check.sh"]),
        ["test check_select_script"]
    );
}

/// local-check.sh's dry run for `paths`: the parts it would run.
fn would_run(paths: &[&str]) -> String {
    let mut args = vec!["--dry-run"];
    args.extend(paths);
    run("local-check.sh", &args, &[])
}

#[test]
fn macos_clippy_follows_target_os_changes_on_linux() {
    let part = "would run clippy-macos:";
    let check = |path: &str, env: &[(&str, &str)]| run("local-check.sh", &["--dry-run", path], env);
    assert!(check("yard/src/cpu_time.rs", &[("LOCAL_CHECK_OS", "Linux")]).contains(part));
    for path in [
        "yard/src/conductor/drive/checks.rs",
        "yard/docs/design/pipeline.md",
    ] {
        assert!(!check(path, &[("LOCAL_CHECK_OS", "Linux")]).contains(part));
    }
    assert!(
        check(
            "README.md",
            &[("LOCAL_CHECK_OS", "Linux"), ("CHECK_SCOPE", "all")]
        )
        .contains(part)
    );
    assert!(
        !check(
            "yard/src/cpu_time.rs",
            &[("LOCAL_CHECK_OS", "Darwin"), ("CHECK_SCOPE", "all")]
        )
        .contains(part)
    );
}

#[test]
fn macos_clippy_sees_removed_deleted_and_untracked_files() {
    let dir = hermetic::TempDir::new("check-select", "macos-diff");
    let root = dir.path();
    let scripts = root.join("yard/scripts");
    std::fs::create_dir_all(scripts.join("quarantine/yard")).unwrap();
    std::fs::create_dir_all(scripts.join("quarantine/app")).unwrap();
    for script in ["local-check.sh", "check-select.sh", "quarantine-skips.sh"] {
        std::fs::copy(
            Path::new(CRATE).join("scripts").join(script),
            scripts.join(script),
        )
        .unwrap();
    }
    git(root, &["init", "-q"]);
    let file = root.join("yard/old.rs");
    std::fs::write(&file, "#[cfg(target_os = \"linux\")]\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "base"]);
    let check = || {
        let output = hermetic::command("bash")
            .arg(scripts.join("local-check.sh"))
            .arg("--dry-run")
            .env("CHECK_BASE", "HEAD")
            .env("LOCAL_CHECK_OS", "Linux")
            .current_dir(root)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("would run clippy-macos:")
    };
    std::fs::write(&file, "// removed cfg\n").unwrap();
    assert!(check());
    std::fs::remove_file(&file).unwrap();
    assert!(check());
    std::fs::write(&file, "#[cfg(target_os = \"linux\")]\n").unwrap();
    std::fs::write(root.join("yard/new.rs"), "#[cfg(target_os = \"linux\")]\n").unwrap();
    assert!(check());
}

#[test]
fn app_target_is_inside_the_guarded_slot_target() {
    let text = run(
        "local-check.sh",
        &["--dry-run", "app/src/main.rs"],
        &[("CARGO_TARGET_DIR", "/slot/target")],
    );
    assert!(text.contains("CARGO_TARGET_DIR=/slot/target/app"), "{text}");
}

#[test]
fn the_check_always_runs_the_scans_clippy_and_the_test_build() {
    let text = would_run(&["yard/src/conductor/mod.rs"]);
    for part in [
        "would run repo-checks: (cd . && sh yard/scripts/repo-checks.sh)",
        "would run quarantine: (cd yard && bash scripts/quarantine-check.sh)",
        "would run fmt: (cd yard && cargo fmt --check)",
        "would run clippy: (cd yard && cargo clippy --all-targets -- -D warnings)",
        "would run build: (cd yard && cargo test --all-targets --no-run)",
        "would run lib-tests: (cd yard && cargo test --lib --no-fail-fast -- base_branch:: conductor::",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    for part in [
        "file-size",
        "suite-tests",
        "lane-uid-tests",
        "would run tests:",
        "console",
        "eval",
        "deploy",
        "app",
    ] {
        assert!(
            !text.contains(&format!("would run {part}")),
            "{part}\n{text}"
        );
    }
}

#[test]
fn the_check_runs_the_gated_parts_their_paths_choose() {
    let text = would_run(&["yard/build.rs"]);
    assert!(
        text.contains("cargo test --no-fail-fast --test suite -- build_script:: build_version::"),
        "{text}"
    );
    let text = would_run(&["yard/src/service/routes.rs"]);
    assert!(
        text.contains(
            "would run app-live: (cd app && cargo test --locked --no-fail-fast live_tests"
        ),
        "{text}"
    );
    assert!(
        text.contains("--test suite -- console_contract::"),
        "{text}"
    );
    let text = would_run(&["yard/console/enrol.js", "yard/eval/measure.py"]);
    assert!(
        text.contains("would run console: (cd yard && bash console/check.sh)"),
        "{text}"
    );
    assert!(
        text.contains("would run eval: (cd yard && python3 eval/run_tests.py)"),
        "{text}"
    );
    let text = would_run(&["yard/deploy/setup/yard-setup"]);
    for command in [
        "would run deploy: (cd yard && python3 -m unittest discover -s deploy)",
        "would run deploy-setup: (cd yard && python3 -m unittest discover -s deploy/setup)",
    ] {
        assert!(text.contains(command), "{text}");
    }
    let text = would_run(&["Makefile"]);
    assert!(text.contains("local-check: chose all"), "{text}");
    assert!(
        text.contains("would run tests: (cd yard && cargo test --all-targets --no-fail-fast --"),
        "{text}"
    );
    assert!(!text.contains("would run lib-tests"), "{text}");
    // A changed test file is a filter of the one `suite` program; lane_uid is
    // a program of its own, run without that filter, and a change to
    // `suite.rs` runs the whole program.
    let ran = |paths: &[&str]| -> Vec<String> {
        would_run(paths)
            .lines()
            .filter_map(|l| l.split_once("cargo test --no-fail-fast --test "))
            .map(|(_, rest)| rest.split(" --skip").next().unwrap().to_string())
            .map(|rest| rest.trim_end_matches([')', ' ']).to_string())
            .collect()
    };
    assert_eq!(
        ran(&["yard/tests/job_end/world.rs", "yard/tests/unit_file.rs"]),
        ["suite -- job_end:: unit_file::"]
    );
    assert_eq!(ran(&["yard/tests/lane_uid.rs"]), ["lane_uid --"]);
    assert_eq!(ran(&["yard/tests/suite.rs"]), ["suite --"]);
}

/// F-4593: a Mac's local check compiles the app's iOS target, so a host
/// check that skips a ticket built on its host (t-917) is backed by it; other
/// hosts do not run it.
#[test]
fn an_app_change_on_a_mac_also_checks_the_ios_target() {
    let ios = "would run app-ios: (cd app && cargo check --locked --target aarch64-apple-ios)";
    let on = |os: &str| {
        run(
            "local-check.sh",
            &["--dry-run", "app/src/lib.rs"],
            &[("LOCAL_CHECK_OS", os)],
        )
    };
    assert!(on("Darwin").contains(ios), "{}", on("Darwin"));
    assert!(!on("Linux").contains("app-ios"), "{}", on("Linux"));
}

/// F-4428: a quarantine entry straight in `quarantine/` makes
/// quarantine-skips.sh fail; the local check fails with it, and does not go on
/// with an empty skip list that would run every quarantined test.
#[test]
fn an_entry_outside_a_workspace_folder_fails_the_local_check() {
    let root = hermetic::temp_path("local-check-legacy-entry");
    let _ = std::fs::remove_dir_all(&root);
    let scripts = root.join("yard/scripts");
    std::fs::create_dir_all(scripts.join("quarantine/yard")).unwrap();
    std::fs::create_dir_all(scripts.join("quarantine/app")).unwrap();
    for script in ["local-check.sh", "check-select.sh", "quarantine-skips.sh"] {
        std::fs::copy(
            Path::new(CRATE).join("scripts").join(script),
            scripts.join(script),
        )
        .unwrap();
    }
    let run = |root: &Path| {
        hermetic::command("bash")
            .arg(root.join("yard/scripts/local-check.sh"))
            .args(["--dry-run", "yard/src/conductor/mod.rs"])
            .output()
            .unwrap()
    };
    let out = run(&root);
    assert!(out.status.success(), "{out:?}");

    std::fs::write(scripts.join("quarantine/old::tests::flaky"), "t-5\n").unwrap();
    let out = run(&root);
    assert!(!out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("old::tests::flaky"), "{text}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("would run tests"));
}

fn git(root: &Path, args: &[&str]) {
    let output = hermetic::command("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

/// t-1051: size never gates. A clone of the repo gets a commit that grows a
/// Rust, a JS and a Markdown file past 800 lines, and the real check entry
/// points run on it: the repo-wide scans, the quarantine check and the local
/// check's dry run. Each must pass, and none may name a size.
#[test]
fn a_file_grown_past_800_lines_passes_every_check() {
    let repo = Path::new(CRATE).parent().unwrap();
    let dir = hermetic::TempDir::new("check-select", "size-gate");
    let clone = dir.path().join("clone");
    git(
        dir.path(),
        &[
            "clone",
            "-q",
            "--no-hardlinks",
            repo.to_str().unwrap(),
            "clone",
        ],
    );
    let big = "// line\n".repeat(1200);
    for file in [
        "yard/src/zz_big.rs",
        "yard/src/zz_big.js",
        "yard/docs/zz_big.md",
    ] {
        std::fs::write(clone.join(file), &big).unwrap();
    }
    git(&clone, &["add", "-A"]);
    git(&clone, &["commit", "-q", "-m", "grow files"]);

    let run = |program: &str, args: &[&str], env: &[(&str, &str)]| {
        let mut command = hermetic::command(program);
        command.args(args).current_dir(&clone);
        for (key, value) in env {
            command.env(key, value);
        }
        let output = command.output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{program} {args:?}\n{text}");
        assert!(!text.to_lowercase().contains("size"), "{program}\n{text}");
    };
    run(
        "sh",
        &[
            "yard/scripts/repo-checks.sh",
            "leak-scan",
            "deploy",
            "briefs",
            "fixtures",
            "hermetic",
        ],
        &[],
    );
    run(
        "bash",
        &["yard/scripts/quarantine-check.sh"],
        &[("QUARANTINE_BASE", "HEAD~1")],
    );
    run(
        "bash",
        &[
            "yard/scripts/local-check.sh",
            "--dry-run",
            "yard/src/zz_big.rs",
            "yard/src/zz_big.js",
            "yard/docs/zz_big.md",
        ],
        &[],
    );
}

/// The CI workflow and the scripts name no size gate.
#[test]
fn ci_and_the_scripts_hold_no_size_gate() {
    let root = Path::new(CRATE).parent().unwrap();
    let workflow = std::fs::read_to_string(root.join(".github/workflows/yard.yml")).unwrap();
    for word in ["file-size", "file_size", "ceilings", "wc -l"] {
        assert!(!workflow.contains(word), "yard.yml mentions {word}");
    }
    for entry in std::fs::read_dir(Path::new(CRATE).join("scripts")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        // The daily report lists big files and gates nothing (t-1054).
        assert!(
            !name.contains("file-size") || name == "file-size-report.sh",
            "{name}"
        );
    }
    assert!(
        !Path::new(CRATE)
            .join("scripts/file-size-ceilings.txt")
            .exists()
    );
}

#[test]
fn the_check_runs_the_listed_guard_for_a_workspace_it_touches() {
    let text = would_run(&["yard/src/conductor/mod.rs"]);
    assert!(
        text.contains("check-listed"),
        "local-check never runs quarantine-skips.sh --check-listed (t-1252)\n{text}"
    );
}

/// A scratch repo holding the lane check's own scripts, stub scans, a fake
/// `cargo` whose `--list` prints `tests` (libtest's terse form) and every other
/// call succeeds, and the quarantine entries `yard_entries` and `app_entries`.
/// Runs local-check.sh (not a dry run) for `paths`: its output and success.
fn lane_check(
    name: &str,
    paths: &[&str],
    tests: &[&str],
    yard_entries: &[&str],
    app_entries: &[&str],
) -> (String, bool) {
    let root = hermetic::temp_path(name);
    let _ = std::fs::remove_dir_all(&root);
    let scripts = root.join("yard/scripts");
    std::fs::create_dir_all(root.join("yard/console")).unwrap();
    std::fs::create_dir_all(root.join("app")).unwrap();
    std::fs::create_dir_all(root.join("bin")).unwrap();
    for (folder, fail) in [
        ("deploy", name == "deploy-fail"),
        ("deploy/setup", name == "setup-fail"),
    ] {
        let dir = root.join("yard").join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("test_sample.py"),
            format!("import unittest\nclass Sample(unittest.TestCase):\n def test_result(self): self.assertTrue({})\n", if fail { "False" } else { "True" }),
        ).unwrap();
    }
    for (ws, entries) in [("yard", yard_entries), ("app", app_entries)] {
        let dir = scripts.join("quarantine").join(ws);
        std::fs::create_dir_all(&dir).unwrap();
        for entry in entries {
            std::fs::write(dir.join(entry), "t-1\n").unwrap();
        }
    }
    for script in ["local-check.sh", "check-select.sh", "quarantine-skips.sh"] {
        std::fs::copy(
            Path::new(CRATE).join("scripts").join(script),
            scripts.join(script),
        )
        .unwrap();
    }
    for stub in ["repo-checks.sh", "quarantine-check.sh"] {
        std::fs::write(scripts.join(stub), "exit 0\n").unwrap();
    }
    std::fs::write(root.join("yard/console/contract.sh"), "exit 0\n").unwrap();
    let list: String = tests.iter().map(|t| format!("{t}: test\n")).collect();
    let cargo =
        format!("#!/bin/sh\ncase \"$*\" in *--list*) printf '%s' '{list}' ;; esac\nexit 0\n");
    let cargo_path = root.join("bin/cargo");
    std::fs::write(&cargo_path, cargo).unwrap();
    hermetic::command("chmod")
        .arg("+x")
        .arg(&cargo_path)
        .status()
        .unwrap();
    let path = format!("{}:{}", root.join("bin").display(), hermetic::SYSTEM_PATH);
    let output = hermetic::command("bash")
        .arg(scripts.join("local-check.sh"))
        .args(paths)
        .env("PATH", path)
        .env("CHECK_BASE", "none")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (text, output.status.success())
}

/// A deploy test failure must stop the lane instead of allowing a broken script through.
#[test]
fn a_failing_deploy_test_fails_the_lane_check() {
    for (name, part) in [("deploy-fail", "deploy"), ("setup-fail", "deploy-setup")] {
        let (text, ok) = lane_check(name, &["yard/deploy/change.py"], &[], &[], &[]);
        assert!(!ok, "{text}");
        assert!(
            text.contains(&format!("local-check: {part} failed")),
            "{text}"
        );
        assert!(text.contains("local-check: total failed"), "{text}");
    }
}

/// A branch that deletes or renames a quarantined test leaves its entry
/// naming no test; the lane check runs the guard and fails on it (t-1252).
#[test]
fn a_lane_check_fails_on_a_stale_entry_of_each_workspace_it_runs() {
    let paths = ["yard/src/conductor/mod.rs", "app/src/ui/cards.rs"];
    let (text, ok) = lane_check(
        "lane-check-fresh",
        &paths,
        &["a::tests::one"],
        &["a::tests::one"],
        &["a::tests::one"],
    );
    assert!(ok, "entries naming tests pass\n{text}");
    assert!(text.contains("yard-check-listed ok"), "{text}");
    assert!(text.contains("app-check-listed ok"), "{text}");
    let (text, ok) = lane_check(
        "lane-check-stale-yard",
        &paths,
        &["a::tests::one"],
        &["a::tests::one", "gone::yard_test"],
        &[],
    );
    assert!(!ok, "{text}");
    assert!(
        text.contains("scripts/quarantine/yard/gone::yard_test names no test")
            && text.contains("rename it to the test's new full name or delete it"),
        "{text}"
    );
    assert!(text.contains("yard-check-listed failed"), "{text}");
    assert!(text.contains("local-check: total failed"), "{text}");
    let (text, ok) = lane_check(
        "lane-check-stale-app",
        &paths,
        &["a::tests::one"],
        &[],
        &["gone::app_test"],
    );
    assert!(!ok, "{text}");
    assert!(
        text.contains("scripts/quarantine/app/gone::app_test names no test"),
        "{text}"
    );
    assert!(text.contains("app-check-listed failed"), "{text}");
}
