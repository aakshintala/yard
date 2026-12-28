//! The first-install build block of `deploy/INSTALL.md`, run as printed with
//! `curl`, `git`, `cargo` and `sudo` stubbed: it builds and installs only the
//! commit it picked.

use crate::hermetic;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const COMMIT: &str = "0123456789012345678901234567890123456789";

/// The first `sh` block after the sentence that opens the first install.
fn block(opening: &str) -> &'static str {
    let guide = include_str!("../deploy/INSTALL.md");
    let (_, after) = guide.split_once(opening).unwrap();
    let (_, after) = after.split_once("```sh\n").unwrap();
    after.split_once("```").unwrap().0
}

/// Run the block with `curl` as `curl` and `git` as `git`, and return whether
/// it succeeded and what it ran after the pick.
fn run(name: &str, curl: &str, git: &str) -> (bool, String) {
    // The guide runs it from `yard/`, for `scripts/mac_check.py`.
    let first = block("On a first install there is no");
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let pick = "";
    run_block(name, first, Some(here), curl, git, pick)
}

/// [`run`] for any block, from `cwd` or an empty directory, with `sudo` also
/// running `sudo`.
fn run_block(
    name: &str,
    block: &str,
    cwd: Option<&std::path::Path>,
    curl: &str,
    git: &str,
    sudo: &str,
) -> (bool, String) {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("install-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("ran");
    let record = |program: &str| format!("echo {program} \"$@\" >>{log:?}");
    for (program, body) in [
        ("curl", curl.to_string()),
        ("git", format!("{}\n{git}", record("git"))),
        ("cargo", record("cargo")),
        ("sudo", format!("{}\n{sudo}", record("sudo"))),
    ] {
        let path = dir.join(program);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let status = hermetic::command("bash")
        .args(["-euc", block])
        .current_dir(cwd.unwrap_or(&dir))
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

/// One `check-macos` run of [`COMMIT`] that ended `success`.
const MAC_PASSED: &str =
    r#"{"name": "check-macos", "id": 1, "check_suite": {"id": 1}, "conclusion": "success"}"#;

#[test]
fn a_successful_pick_is_checked_out_built_and_installed() {
    let answer = github(MAC_PASSED);
    let (ok, ran) = run("picked", &answer, "");
    assert!(ok, "{ran}");
    let start = format!("git checkout --detach {COMMIT}\ncargo build --release\nsudo install");
    assert!(ran.starts_with(&start), "{ran}");
}

#[test]
fn a_failed_pick_or_checkout_builds_and_installs_nothing() {
    let answer = github(MAC_PASSED);
    let failed = github(
        r#"{"name": "check-macos", "id": 1, "check_suite": {"id": 1}, "conclusion": "failure"}"#,
    );
    // A full first page of skipped runs, and the failure on the second.
    let skipped =
        r#"{"name": "check-macos", "id": 2, "check_suite": {"id": 2}, "conclusion": "skipped"}"#;
    let paged = format!(
        "case \"$*\" in\n*'&page=2') echo '{{\"check_runs\": [{{\"name\": \"check-macos\", \"id\": 1, \
         \"check_suite\": {{\"id\": 1}}, \"conclusion\": \"failure\"}}]}}' ;;\n\
         *check-runs*) echo '{{\"check_runs\": [{}]}}' ;;\n\
         *) echo '  \"head_sha\": \"{COMMIT}\",' ;;\nesac",
        vec![skipped; 100].join(",")
    );
    for (name, curl, git, expected) in [
        ("refused", "exit 22", "", String::new()),
        ("no-run", "echo '{\"total_count\": 0}'", "", String::new()),
        ("mac-failed", failed.as_str(), "", String::new()),
        ("mac-failed-page-2", paged.as_str(), "", String::new()),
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

/// A host's checkout may be from before `mac_check.py`: the upgrade block
/// reads it from main.
#[test]
fn the_upgrade_block_needs_no_script_in_the_checkout() {
    let block =
        block("On a host that already runs `yardd`").replace("<owner/name>", "example/widgets");
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/mac_check.py");
    let git = format!("[ \"$1\" != show ] || cat '{script}'");
    let pick = format!("case \"$*\" in *'deploy pick'*) echo {COMMIT} ;; esac");
    let (ok, ran) = run_block("upgrade", &block, None, &github(MAC_PASSED), &git, &pick);
    assert!(ok, "{ran}");
    assert!(
        ran.contains(&format!("git checkout --detach {COMMIT}\ncargo build")),
        "{ran}"
    );
}

/// A commit no `check-macos` run covers: a Linux host takes it, a Mac refuses
/// it before any checkout.
#[test]
fn a_commit_with_no_mac_check_is_taken_on_linux_only() {
    let (ok, ran) = run("unchecked", &github(""), "");
    if cfg!(target_os = "macos") {
        assert!(!ok, "{ran}");
        assert_eq!(ran, "", "nothing runs after the pick");
    } else {
        assert!(ok, "{ran}");
        let start = format!("git checkout --detach {COMMIT}\ncargo build --release\nsudo install");
        assert!(ran.starts_with(&start), "{ran}");
    }
}
