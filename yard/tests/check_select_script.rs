//! `scripts/check-select.sh`, which chooses the local check's tests from the
//! paths a change touches, and `scripts/local-check.sh`, which runs what it
//! chose (ci-throughput.md section 4, t-861). Both are given paths in place of
//! the diff, so no git or base is needed; the check runs `--dry-run`.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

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
        ["lib conductor::"]
    );
    assert_eq!(
        chosen(&["yard/src/ports/git/mod.rs", "yard/src/worker/runner.rs"]),
        ["lib ports::", "lib worker::"]
    );
    assert_eq!(
        chosen(&["yard/tests/end_to_end/receipts.rs", "yard/tests/job_end.rs"]),
        ["test end_to_end", "test job_end"]
    );
    assert_eq!(chosen(&["yard/harness/src/lib.rs"]), ["harness"]);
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
            "lib service::",
            "test console_contract",
            "test service"
        ]
    );
    assert!(chosen(&["yard/src/types.rs"]).contains(&"app-live".to_string()));
    assert_eq!(
        chosen(&["yard/console/app.js"]),
        ["console", "lib service::", "test console_contract"]
    );
    assert_eq!(chosen(&["yard/docs/design/console-api.md"]), ["console"]);
    assert_eq!(chosen(&["yard/eval/measure.py"]), ["eval"]);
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
fn the_check_always_runs_the_scans_clippy_and_the_test_build() {
    let text = would_run(&["yard/src/conductor/mod.rs"]);
    for part in [
        "would run repo-checks: (cd . && sh yard/scripts/repo-checks.sh)",
        "would run quarantine: (cd yard && bash scripts/quarantine-check.sh)",
        "would run fmt: (cd yard && cargo fmt --check)",
        "would run clippy: (cd yard && cargo clippy --all-targets -- -D warnings)",
        "would run build: (cd yard && cargo test --all-targets --no-run)",
        "would run lib-tests: (cd yard && cargo test --lib --no-fail-fast -- conductor::",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    for part in [
        "file-size",
        "test-binaries",
        "would run tests:",
        "console",
        "eval",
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
        text.contains("cargo test --no-fail-fast --test build_script --test build_version --"),
        "{text}"
    );
    let text = would_run(&["yard/src/service/routes.rs"]);
    assert!(
        text.contains(
            "would run app-live: (cd app && cargo test --locked --no-fail-fast live_tests"
        ),
        "{text}"
    );
    assert!(text.contains("--test console_contract"), "{text}");
    let text = would_run(&["yard/console/app.js", "yard/eval/measure.py"]);
    assert!(
        text.contains("would run console: (cd yard && bash console/check.sh)"),
        "{text}"
    );
    assert!(
        text.contains("would run eval: (cd yard && python3 -m unittest discover -s eval)"),
        "{text}"
    );
    let text = would_run(&["Makefile"]);
    assert!(text.contains("local-check: chose all"), "{text}");
    assert!(
        text.contains("would run tests: (cd yard && cargo test --all-targets --no-fail-fast --"),
        "{text}"
    );
    assert!(!text.contains("would run lib-tests"), "{text}");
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

/// t-1051: size never gates. Nothing in CI or the local check reads file size,
/// so a change that grows a file past 800 lines selects the same parts as any
/// other change.
#[test]
fn a_file_grown_past_800_lines_gates_nothing() {
    let root = Path::new(CRATE).parent().unwrap();
    let dir = std::env::temp_dir().join(format!("size-gate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let big = dir.join("big.rs");
    std::fs::write(&big, "// line\n".repeat(1200)).unwrap();
    let big = big.to_str().unwrap();
    let small = would_run(&["yard/src/conductor/mod.rs"]);
    let grown = would_run(&["yard/src/conductor/mod.rs", big]);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!grown.contains("size"), "{grown}");
    assert_eq!(
        small.lines().filter(|l| l.contains("would run")).count() <= grown.lines().count(),
        true
    );
    // CI: no step, and no script, reads file size.
    let workflow = std::fs::read_to_string(root.join(".github/workflows/yard.yml")).unwrap();
    for word in ["file-size", "file_size", "ceilings", "wc -l"] {
        assert!(!workflow.contains(word), "yard.yml mentions {word}");
    }
    for entry in std::fs::read_dir(Path::new(CRATE).join("scripts")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.contains("file-size"), "{name}");
    }
    assert!(!Path::new(CRATE).join("file-size-ceilings.txt").exists());
}
