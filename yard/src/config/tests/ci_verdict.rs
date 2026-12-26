//! `ci_verdict` loads only with what makes it safe (ci-throughput.md
//! section 1): test jobs to read and a second review that holds the files
//! deciding which tests run.

use super::*;

const JOBS: &str = "ci_test_jobs = [{ job = \"test (linux)\", artifact = \"yard-junit-linux\" }]\n";
const SECOND: &str =
    "[repos.\"example/widgets\".second_review]\npaths = [\"src\"]\nrole = \"surveyor\"\n";

/// The sample config with `keys` in the repo's table and `tables` after it.
fn load(keys: &str, tables: &str) -> Result<Config, String> {
    let text = testing::full("yard.db");
    let header = "[repos.\"example/widgets\"]\n";
    assert!(text.contains(header), "the sample repo table moved");
    let text = text.replacen(header, &format!("{header}{keys}"), 1);
    Config::parse(&format!("{text}\n{tables}"), Path::new("")).map_err(|e| e.to_string())
}

#[test]
fn ci_verdict_without_test_jobs_is_refused_at_load() {
    let error = load("ci_verdict = \"known_failing\"\n", SECOND).unwrap_err();
    assert!(error.contains("ci_verdict needs ci_test_jobs"), "{error}");
}

#[test]
fn ci_verdict_without_a_second_review_is_refused_at_load() {
    let keys = format!("ci_verdict = \"strict\"\n{JOBS}");
    let error = load(&keys, "").unwrap_err();
    assert!(
        error.contains("ci_verdict needs a second_review"),
        "{error}"
    );
}

#[test]
fn ci_verdict_with_both_loads_and_holds_the_verdict_files() {
    let keys = format!("ci_verdict = \"known_failing\"\n{JOBS}");
    let config = load(&keys, SECOND).unwrap();
    let repo = &config.repos["example/widgets"];
    let paths = repo.second_review_gate().unwrap().check_paths;
    assert!(
        paths.contains(&".config/nextest.toml".to_string()),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"yard/scripts/quarantine".to_string()),
        "{paths:?}"
    );
    // One file per quarantine entry: adding or deleting one is held.
    let entry = "yard/scripts/quarantine/yard/a::tests::b".to_string();
    assert_eq!(
        crate::config::paths_under(&paths, std::slice::from_ref(&entry)),
        [entry]
    );
    // Unset, nothing is required.
    assert!(load("", "").is_ok());
}
