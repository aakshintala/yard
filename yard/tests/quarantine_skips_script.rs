//! `scripts/quarantine-skips.sh` (t-969, t-983): it reads one file per entry
//! from one workspace's folder, `scripts/quarantine/<workspace>/`, and prints
//! libtest skips or a nextest filterset, or checks each entry against the
//! compiled test list `cargo nextest list` or libtest's `--list` printed.

use crate::hermetic;

use std::path::{Path, PathBuf};
use std::process::Output;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// A copy of the script beside a `quarantine/` directory holding a README,
/// `yard` entries (name, content) in `yard/` and one other entry in `app/`.
fn setup(name: &str, entries: &[(&str, &str)]) -> PathBuf {
    let root = hermetic::temp_path(name);
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("quarantine");
    std::fs::create_dir_all(dir.join("yard")).unwrap();
    std::fs::create_dir_all(dir.join("app")).unwrap();
    std::fs::copy(
        Path::new(CRATE).join("scripts/quarantine-skips.sh"),
        root.join("quarantine-skips.sh"),
    )
    .unwrap();
    std::fs::write(dir.join("README"), "the rule\n").unwrap();
    std::fs::write(dir.join("app/ui::other"), "t-9\n").unwrap();
    for (name, content) in entries {
        std::fs::write(dir.join("yard").join(name), content).unwrap();
    }
    root
}

fn output(root: &Path, args: &[&str]) -> Output {
    hermetic::command("bash")
        .arg(root.join("quarantine-skips.sh"))
        .args(args)
        .output()
        .unwrap()
}

fn run(root: &Path, args: &[&str]) -> String {
    let out = output(root, args);
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

const ENTRIES: [(&str, &str); 2] = [
    ("a::tests::one", "t-1\n"),
    ("b::two", "t-2\nflakes under load\n"),
];

#[test]
fn each_entry_file_is_a_libtest_skip_and_the_readme_is_not() {
    let root = setup("quarantine-skips-libtest", &ENTRIES);
    assert_eq!(
        run(&root, &["yard"]),
        "--skip\na::tests::one\n--skip\nb::two\n"
    );
}

/// The ticket's check runs the script as `sh`: it must still list the skips.
#[test]
fn started_by_sh_it_lists_the_skips() {
    let root = setup("quarantine-skips-sh", &ENTRIES);
    let out = hermetic::command("sh")
        .arg(root.join("quarantine-skips.sh"))
        .arg("yard")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "--skip\na::tests::one\n--skip\nb::two\n"
    );
}

#[test]
fn nextest_excludes_each_entry_by_full_name() {
    let root = setup("quarantine-skips-nextest", &ENTRIES);
    assert_eq!(
        run(&root, &["yard", "--nextest"]),
        "not (test(=a::tests::one) | test(=b::two))\n"
    );
}

#[test]
fn an_empty_quarantine_skips_nothing() {
    let root = setup("quarantine-skips-empty", &[]);
    assert_eq!(run(&root, &["yard"]), "");
    assert_eq!(run(&root, &["yard", "--nextest"]), "all()\n");
}

#[test]
fn each_workspace_reads_only_its_own_folder() {
    let root = setup("quarantine-skips-workspace", &ENTRIES);
    assert_eq!(run(&root, &["app"]), "--skip\nui::other\n");
    assert_eq!(
        run(&root, &["app", "--nextest"]),
        "not (test(=ui::other))\n"
    );
}

#[test]
fn an_entry_file_outside_a_workspace_folder_fails_every_mode() {
    let root = setup("quarantine-skips-legacy", &ENTRIES);
    std::fs::write(root.join("quarantine/old::tests::flaky"), "t-5\n").unwrap();
    let list = list(&root);
    for args in [
        vec!["yard"],
        vec!["app", "--nextest"],
        vec!["yard", "--check-listed", list.to_str().unwrap()],
    ] {
        let out = output(&root, &args);
        assert!(!out.status.success(), "{args:?}: {out:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.contains("old::tests::flaky"), "{args:?}: {err}");
    }
}

#[test]
fn no_workspace_is_refused() {
    let root = setup("quarantine-skips-no-workspace", &ENTRIES);
    assert!(!output(&root, &[]).status.success());
    assert!(!output(&root, &["--nextest"]).status.success());
}

/// A `cargo nextest list --message-format json` list, cut to the fields the
/// check reads: two binaries, one test of the second left out by a filter.
fn list(root: &Path) -> PathBuf {
    let path = root.join("binaries.json");
    std::fs::write(
        &path,
        r#"{"rust-build-meta":{},"test-count":3,"rust-suites":{
          "yard":{"binary-id":"yard","testcases":{
            "a::tests::one":{"kind":"test","ignored":false,"filter-match":{"status":"mismatch","reason":"expression"}},
            "a::tests::kept":{"kind":"test","ignored":false,"filter-match":{"status":"matches"}}}},
          "yard::it":{"binary-id":"yard::it","testcases":{
            "b::two":{"kind":"test","ignored":false,"filter-match":{"status":"mismatch","reason":"expression"}}}}}}"#,
    )
    .unwrap();
    path
}

#[test]
fn check_listed_passes_when_every_entry_is_a_compiled_test() {
    let root = setup("quarantine-skips-listed", &ENTRIES);
    let list = list(&root);
    let text = run(&root, &["yard", "--check-listed", list.to_str().unwrap()]);
    assert!(text.contains("2 yard entries"), "{text}");
}

#[test]
fn check_listed_fails_naming_an_entry_no_compiled_test_has() {
    // A test renamed, a module moved, and an entry left in the wrong
    // workspace: none is a full name in the list, though each shares words with one.
    let root = setup(
        "quarantine-skips-stale",
        &[
            ("a::tests::one", "t-1\n"),
            ("a::tests::on", "t-2\n"),
            ("c::tests::one", "t-3\n"),
        ],
    );
    let list = list(&root);
    let out = output(&root, &["yard", "--check-listed", list.to_str().unwrap()]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "should fail: {text}");
    assert!(
        text.contains("quarantine/yard/a::tests::on names no test"),
        "{text}"
    );
    assert!(
        text.contains("quarantine/yard/c::tests::one names no test"),
        "{text}"
    );
    assert!(!text.contains("a::tests::one names"), "{text}");

    let app = output(&root, &["app", "--check-listed", list.to_str().unwrap()]);
    let text = String::from_utf8_lossy(&app.stdout);
    assert!(
        !app.status.success(),
        "app's ui::other is no yard test: {text}"
    );
    assert!(
        text.contains("quarantine/app/ui::other names no test"),
        "{text}"
    );
}

/// The lane check's list (t-1252): libtest's `-- --list --format terse`, one
/// `<name>: test` line per test across every target, a bench or a blank line
/// between targets. A branch that deletes `a::tests::one` leaves its entry
/// naming no test, and the check fails as CI's would.
#[test]
fn check_listed_reads_libtest_terse_list_and_fails_a_deleted_test() {
    let root = setup("quarantine-skips-libtest", &ENTRIES);
    let path = root.join("libtest.txt");
    std::fs::write(
        &path,
        "a::tests::one: test\na::tests::kept: test\n\nb::two: test\nb::bench: bench\n",
    )
    .unwrap();
    let text = run(&root, &["yard", "--check-listed", path.to_str().unwrap()]);
    assert!(text.contains("2 yard entries"), "{text}");

    std::fs::write(&path, "a::tests::kept: test\n\nb::two: test\n").unwrap();
    let out = output(&root, &["yard", "--check-listed", path.to_str().unwrap()]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "should fail: {text}");
    assert!(
        text.contains("quarantine/yard/a::tests::one names no test"),
        "{text}"
    );
    assert!(text.contains("rename it"), "{text}");
}

/// A list the CI step never wrote (its `cargo nextest list` failed to compile
/// the tests) is empty, or missing: no test list at all. The check fails with
/// one line saying the tests did not build, and names no entry stale, since
/// no entry names no test a list that did not exist could show (t-2094).
#[test]
fn check_listed_on_an_empty_or_missing_list_says_the_tests_did_not_build() {
    let root = setup("quarantine-skips-no-build", &ENTRIES);
    let empty = root.join("empty.json");
    std::fs::write(&empty, "").unwrap();
    let missing = root.join("missing.json");
    for path in [empty, missing] {
        let out = output(&root, &["yard", "--check-listed", path.to_str().unwrap()]);
        let text = String::from_utf8_lossy(&out.stdout);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{path:?}: {text} {err}");
        assert!(!text.contains("names no test"), "{path:?}: {text}");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1, "{path:?}: {text}");
        assert!(lines[0].contains("did not build"), "{path:?}: {text}");
    }
}
