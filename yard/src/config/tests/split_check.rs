//! Tests of a split check: `check_build` and `check_test` (t-862).

use super::*;

const CHECK: &str = "check = \"cargo test\"\n";

/// The example config with its widgets check line swapped for `lines`.
fn with_check(lines: &str) -> String {
    let text = testing::text("yard.db");
    let swapped = text.replacen(CHECK, lines, 1);
    assert_ne!(swapped, text);
    swapped
}

fn refusal(lines: &str) -> String {
    Config::parse(&with_check(lines), Path::new(""))
        .unwrap_err()
        .to_string()
}

#[test]
fn a_split_check_loads_and_its_line_runs_the_test_after_the_build() {
    let text = with_check(
        "check_build = \"cargo nextest archive --archive-file {archive}\"\n\
         check_test = \"cargo nextest run --archive-file {archive} --workspace-remap {source}\"\n",
    );
    let config = Config::parse(&text, Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    let split = repo.check_split().unwrap();
    assert_eq!(
        split.build,
        "cargo nextest archive --archive-file {archive}"
    );
    assert_eq!(
        repo.check_line(),
        format!("{} && {}", split.build, split.test)
    );
}

#[test]
fn a_repo_that_does_not_split_keeps_its_check() {
    let config = Config::parse(&testing::text("yard.db"), Path::new("")).unwrap();
    let repo = &config.repos["example/widgets"];
    assert_eq!(repo.check_split(), None);
    assert_eq!(repo.check_line(), "cargo test");
}

#[test]
fn a_split_check_with_a_half_missing_or_no_archive_fails_the_load() {
    let error = refusal("check_build = \"make {archive}\"\n");
    assert!(error.contains("example/widgets"), "{error}");
    assert!(error.contains("without `check_test`"), "{error}");
    let error = refusal("check_test = \"run {archive}\"\n");
    assert!(error.contains("without `check_build`"), "{error}");
    let error = refusal("check_build = \"make\"\ncheck_test = \"run {archive}\"\n");
    assert!(
        error.contains("`check_build` does not name {archive}"),
        "{error}"
    );
    let error = refusal("check_build = \"make {archive}\"\ncheck_test = \"run\"\n");
    assert!(
        error.contains("`check_test` does not name {archive}"),
        "{error}"
    );
}

#[test]
fn check_with_a_split_or_no_check_at_all_fails_the_load() {
    let error = refusal(&format!(
        "{CHECK}check_build = \"make {{archive}}\"\ncheck_test = \"run {{archive}}\"\n"
    ));
    assert!(error.contains("a split check sets only the two"), "{error}");
    let error = refusal("");
    assert!(error.contains("sets no check"), "{error}");
}
