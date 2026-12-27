//! `scripts/macos-due.py` (t-2337): the timed Mac tests skip a commit they
//! already passed on, and test every other.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::os::unix::fs::PermissionsExt;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// A `gh` that says `check-macos` passed on commit `tested`, and was skipped
/// on every other.
const GH: &str = r#"#!/bin/sh
for path; do :; done
case "$path" in
  repos/example/widgets/commits/tested/check-runs\?check_name=check-macos\&*)
    echo '[{"check_runs": [{"conclusion": "failure"}]}, {"check_runs": [{"conclusion": "success"}]}]' ;;
  repos/example/widgets/commits/new/check-runs\?check_name=check-macos\&*)
    echo '[{"check_runs": [{"conclusion": "skipped"}]}]' ;;
  *) exit 1 ;;
esac
"#;

/// What the script writes to the job's outputs for `event` on `commit`.
fn due(event: &str, commit: &str) -> String {
    let dir = hermetic::TempDir::new("macos-due", &format!("{event}-{commit}"));
    let gh = dir.path().join("gh");
    std::fs::write(&gh, GH).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let outputs = dir.path().join("outputs");
    let path = format!("{}:{}", dir.path().display(), hermetic::SYSTEM_PATH);
    let ran = hermetic::command("python3")
        .arg(std::path::Path::new(CRATE).join("scripts/macos-due.py"))
        .env("PATH", path)
        .env("EVENT", event)
        .env("GITHUB_REPOSITORY", "example/widgets")
        .env("GITHUB_SHA", commit)
        .env("GITHUB_OUTPUT", &outputs)
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
    std::fs::read_to_string(outputs).unwrap()
}

#[test]
fn a_timed_run_skips_only_a_commit_that_already_passed() {
    assert_eq!(due("schedule", "tested"), "due=false\n");
    assert_eq!(due("schedule", "new"), "due=true\n");
    // What cannot be read is tested, and a hand start always is.
    assert_eq!(due("schedule", "unreadable"), "due=true\n");
    assert_eq!(due("workflow_dispatch", "tested"), "due=true\n");
}
