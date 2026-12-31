//! Repository log parsing and durable failure grouping. Edit for this scenario.
use crate::store::testing::{store, ticket};
const REPO: &str = "example/widgets";
const HOUR_MS: i64 = 3_600_000;

/// A cause the repo's `failed_test_pattern` reads from a job's log
/// groups when two tickets share it, and not when each has its own (t-1720).
#[test]
fn a_cause_the_repos_pattern_names_groups_only_when_it_is_the_same() {
    use crate::ports::github::{FailedTestPattern, log_failed_tests};
    let pattern = FailedTestPattern::new(r"^MISSED (\S+): ").unwrap();
    let cause = |at: &str| {
        let log = format!("2026-12-24T10:00:00.0000000Z MISSED {at}: replace f with ()");
        log_failed_tests(Some(&pattern), &log)
    };
    let (store, _clock) = store();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[]).id;
    let c = ticket(&store, "c", &[]).id;
    store
        .note_failed_tests(a, "c1", &cause("src/lua.rs:1112:9"), &[])
        .unwrap();
    store
        .note_failed_tests(b, "c2", &cause("src/delete.rs:325:47"), &[])
        .unwrap();
    assert!(store.group_failures(REPO, 24 * HOUR_MS).unwrap().is_empty());

    store
        .note_failed_tests(c, "c3", &cause("src/lua.rs:1112:9"), &[])
        .unwrap();
    let posts = store.group_failures(REPO, 24 * HOUR_MS).unwrap();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert!(
        posts[0].body.contains(&format!(
            "\nTest: src/lua.rs:1112:9\nTickets of {REPO}: {a}, {c}\n"
        )),
        "{}",
        posts[0].body
    );
}
