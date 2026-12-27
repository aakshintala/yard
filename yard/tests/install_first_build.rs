//! The first-install build block of `deploy/INSTALL.md`, run as printed with
//! `curl`, `git`, `cargo` and `sudo` stubbed: it builds and installs only the
//! commit it picked.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const COMMIT: &str = "0123456789012345678901234567890123456789";

/// The first `sh` block after the sentence that opens the first install.
fn block() -> &'static str {
    let guide = include_str!("../deploy/INSTALL.md");
    let (_, after) = guide.split_once("On a first install there is no").unwrap();
    let (_, after) = after.split_once("```sh\n").unwrap();
    after.split_once("```").unwrap().0
}

/// Run the block with `curl` as `curl` and `git` as `git`, and return whether
/// it succeeded and what it ran after the pick.
fn run(name: &str, curl: &str, git: &str) -> (bool, String) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("install-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("ran");
    let record = |program: &str| format!("echo {program} \"$@\" >>{log:?}");
    for (program, body) in [
        ("curl", curl.to_string()),
        ("git", format!("{}\n{git}", record("git"))),
        ("cargo", record("cargo")),
        ("sudo", record("sudo")),
    ] {
        let path = dir.join(program);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let status = hermetic::command("bash")
        .args(["-c", block()])
        // The guide runs it from `yard/`, for `scripts/mac_check.py`.
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
        .status()
        .unwrap();
    let ran = std::fs::read_to_string(&log).unwrap_or_default();
    (status.success(), ran)
}

/// A `curl` that lists one green push run, and `checks` as its commit's
/// `check-macos` runs.
fn github(checks: &str) -> String {
    format!(
        "case \"$*\" in\n*check-runs*) echo '{{\"check_runs\": [{checks}]}}' ;;\n\
         *) echo '  \"head_sha\": \"{COMMIT}\",' ;;\nesac"
    )
}

#[test]
fn a_successful_pick_is_checked_out_built_and_installed() {
    let answer = github("");
    let (ok, ran) = run("picked", &answer, "");
    assert!(ok, "{ran}");
    let start = format!("git checkout --detach {COMMIT}\ncargo build --release\nsudo install");
    assert!(ran.starts_with(&start), "{ran}");
}

#[test]
fn a_failed_pick_or_checkout_builds_and_installs_nothing() {
    let answer = github("");
    let failed = github(
        r#"{"name": "check-macos", "id": 1, "check_suite": {"id": 1}, "conclusion": "failure"}"#,
    );
    for (name, curl, git, expected) in [
        ("refused", "exit 22", "", String::new()),
        ("no-run", "echo '{\"total_count\": 0}'", "", String::new()),
        ("mac-failed", failed.as_str(), "", String::new()),
        (
            "checkout",
            answer.as_str(),
            "exit 1",
            format!("git checkout --detach {COMMIT}\n"),
        ),
    ] {
        let (ok, ran) = run(name, curl, git);
        assert!(!ok, "{name}: {ran}");
        assert_eq!(ran, expected, "{name}");
    }
}
