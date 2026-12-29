//! The tests a failed check named, which the next check runs first
//! (ci-throughput.md section 5, "Order of tests").

use super::*;

fn failed(commit: &str, tests: &[&str], running: Option<&[&str]>) -> Event {
    let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    Event::CheckFailed {
        job: JobId(2),
        commit: sha(commit),
        tests: names(tests),
        running: running.map(names),
        log: "log-2".to_string(),
        named: false,
    }
}

/// A failed check's failed and still-running tests are kept across the
/// repair that follows, replaced by the next failure, and dropped when a
/// check passes.
#[test]
fn a_failed_checks_tests_are_kept_until_a_check_passes() {
    let mut events = vec![
        claimed(),
        asked(&[]),
        Event::Built {
            job: JobId(1),
            commit: sha("c1"),
            node: None,
        },
        failed("c1", &["widgets::a"], Some(&["widgets::slow"])),
    ];
    assert_eq!(
        Facts::fold(&events).failed_last,
        vec!["widgets::a".to_string(), "widgets::slow".to_string()]
    );
    events.push(Event::Built {
        job: JobId(3),
        commit: sha("c2"),
        node: None,
    });
    assert_eq!(
        Facts::fold(&events).failed_last.len(),
        2,
        "kept for c2's check"
    );
    events.push(failed("c2", &["widgets::b"], None));
    assert_eq!(
        Facts::fold(&events).failed_last,
        vec!["widgets::b".to_string()]
    );
    events.push(Event::Checked {
        job: JobId(4),
        commit: sha("c2"),
        receipt: None,
    });
    assert!(Facts::fold(&events).failed_last.is_empty());
}
