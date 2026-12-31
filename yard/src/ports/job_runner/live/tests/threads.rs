//! A check's threads under the host's `build_threads` (`docs/design/repos.md`,
//! Amendment 2026-12-12).

use super::*;

fn order(builds: Option<u32>, build_threads: Option<u32>, check_env: &[&str]) -> CheckOrder {
    CheckOrder {
        first: None,
        builds,
        build_threads,
        split: None,
        check: "true".to_string(),
        check_tests: None,
        test_report: None,
        base_branch: "main".to_string(),
        check_timeout_ms: 1,
        check_env: check_env.iter().map(|entry| entry.to_string()).collect(),
        base_timeout_ms: None,
        failed_test_pattern: None,
        passed_test_pattern: None,
        running_test_pattern: None,
        cache_max_gb: None,
        phase: None,
        failed_first: Vec::new(),
        compare_base: false,
    }
}

fn both(n: &str) -> [(&'static str, String); 2] {
    [
        ("RUST_TEST_THREADS", n.to_string()),
        ("CARGO_BUILD_JOBS", n.to_string()),
    ]
}

/// Set, `build_threads` is what the check gets for both variables in place
/// of the cores over the cap, with or without a cap; a `check_env` entry
/// naming one keeps it from being set. Unset, section 5's division holds.
#[test]
fn build_threads_set_is_each_checks_threads_unless_check_env_names_them() {
    let share = |builds, threads, env| super::super::build_share(&order(builds, threads, env), 24);
    assert_eq!(share(Some(12), Some(6), &[]), both("6"));
    assert_eq!(share(None, Some(6), &[]), both("6"));
    assert_eq!(share(Some(12), None, &[]), both("2"));
    assert_eq!(share(Some(4), Some(0), &[]), both("6"), "0 is unset");
    assert_eq!(
        share(Some(12), Some(6), &["CARGO_BUILD_JOBS=2"]),
        [("RUST_TEST_THREADS", "6".to_string())]
    );
    assert!(
        share(
            Some(12),
            Some(6),
            &["RUST_TEST_THREADS", "CARGO_BUILD_JOBS"]
        )
        .is_empty()
    );
}

/// A runner given its host's `build_threads` records them in each check it
/// orders, beside the cap the gate fills.
#[test]
fn a_hosts_build_threads_reach_the_check_it_orders() {
    let setup = Setup::new("check-build-threads");
    let runner = LiveJobRunner::new(setup.config()).with_build_threads(Some(6));
    let spec = JobSpec {
        builds: Some(12),
        ..setup.spec(JobKind::Check)
    };
    let check = runner.prepare(&spec).unwrap().check.unwrap();
    assert_eq!((check.builds, check.build_threads), (Some(12), Some(6)));
    let plain = LiveJobRunner::new(setup.config());
    let check = plain.prepare(&spec).unwrap().check.unwrap();
    assert_eq!(check.build_threads, None);
}

#[test]
fn an_order_carries_its_repos_timeouts_to_the_runner() {
    let setup = Setup::new("order-timeouts");
    let order = CheckOrder {
        first: None,
        builds: Some(5),
        build_threads: None,
        split: None,
        check: "true".to_string(),
        check_tests: None,
        base_branch: "develop".to_string(),
        check_timeout_ms: 5_400_000,
        check_env: Vec::new(),
        base_timeout_ms: Some(600_000),
        failed_test_pattern: None,
        passed_test_pattern: None,
        cache_max_gb: None,
        running_test_pattern: None,
        test_report: None,
        phase: None,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let runner = LiveJobRunner::new(setup.config().with_check(&order));
    assert_eq!(runner.check_order(), order);
    // An older order without a base timeout takes the check's.
    let older = CheckOrder {
        base_timeout_ms: None,
        ..order
    };
    let runner = LiveJobRunner::new(setup.config().with_check(&older));
    assert_eq!(runner.check_order().base_timeout_ms, Some(5_400_000));
}
