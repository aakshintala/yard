//! `scripts/macos-due.py` (t-2337): the timed Mac tests skip a commit they
//! already passed on, and test every other.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::os::unix::fs::PermissionsExt;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// A `gh` with the `check-macos` runs of each commit; a check suite is one
/// workflow run.
const GH: &str = r#"#!/bin/sh
run() { echo "{\"name\": \"check-macos\", \"id\": $1, \"check_suite\": {\"id\": $2}, \"conclusion\": \"$3\"}"; }
page() { echo "[{\"check_runs\": [$1]}]"; }
for path; do :; done
case "$path" in
  *\?check_name=check-macos\&filter=all\&*) ;;
  *) exit 1 ;;
esac
case "$path" in
  */commits/tested/*) page "$(run 1 1 success),$(run 2 2 skipped)" ;;
  */commits/rerun/*) page "$(run 1 1 failure),$(run 2 1 success)" ;;
  */commits/failed-later/*) page "$(run 1 1 success),$(run 2 2 failure)" ;;
  */commits/new/*) page "" ;;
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
    // A rerun replaces its own run's failure; another run's does not.
    assert_eq!(due("schedule", "rerun"), "due=false\n");
    assert_eq!(due("schedule", "failed-later"), "due=true\n");
    // What cannot be read is tested, and a hand start always is.
    assert_eq!(due("schedule", "unreadable"), "due=true\n");
    assert_eq!(due("workflow_dispatch", "tested"), "due=true\n");
}
