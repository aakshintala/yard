use std::time::Duration;

use serde_json::json;

use super::*;
use crate::store::PostFilter;
use crate::store::testing::{store, ticket};

const REPO: &str = "example/widgets";

fn posted(store: &Store, ticket: TicketId, payload: Value) {
    store
        .append_event(ticket, VERDICT_POSTED, &payload)
        .unwrap();
}

/// The last verdict before the merge is the one read, and only a success
/// that forgave something counts.
#[test]
fn a_merged_ticket_s_last_verdict_gives_what_it_forgave() {
    let (store, _clock) = store();
    let merged = ticket(&store, "merged", &[]).id;
    posted(
        &store,
        merged,
        json!({"head": "a", "state": "failure", "forgiven": ["x"]}),
    );
    posted(
        &store,
        merged,
        json!({"head": "b", "state": "success", "forgiven": ["yard/test: b t"]}),
    );
    store
        .append_event(merged, "merge.done", &json!({"pr": 7, "commit": "m1"}))
        .unwrap();
    // After the merge: not the verdict merged on.
    posted(
        &store,
        merged,
        json!({"head": "c", "state": "success", "forgiven": ["late"]}),
    );
    let open = ticket(&store, "open", &[]).id;
    posted(
        &store,
        open,
        json!({"head": "d", "state": "success", "forgiven": ["y"]}),
    );

    let found = store.verdicts_forgiven(REPO).unwrap();
    assert_eq!(
        found,
        vec![Forgave {
            ticket: merged,
            pr: 7,
            tests: vec!["yard/test: b t".to_string()],
            masked: BTreeSet::new(),
        }]
    );
    assert_eq!(
        store.merge_commits(REPO).unwrap(),
        BTreeMap::from([(merged, "m1".to_string())])
    );

    store
        .record_masked(merged, 7, "yard/test: b t", "t-9 merged")
        .unwrap();
    let found = store.verdicts_forgiven(REPO).unwrap();
    assert!(found[0].masked.contains("yard/test: b t"));
    let alerts = store
        .read_posts(&PostFilter {
            addressee: "coordinator",
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        })
        .unwrap();
    assert_eq!(alerts.len(), 1);
    assert!(
        alerts[0].body.contains("yard/test: b t"),
        "{}",
        alerts[0].body
    );
}

/// Measure 1 counts each head once, by its last decided verdict; measures 2
/// and 4 read the merged tickets' verdicts; only the window counts.
#[test]
fn the_measures_count_heads_runs_forgiven_and_masked_in_the_window() {
    let (store, clock) = store();
    let since = store.now();
    let one = ticket(&store, "one", &[]).id;
    let failures = |tests: Value, other: Value| json!({"tests": tests, "other": other});
    // A head that failed only on main's tests while main was red.
    posted(
        &store,
        one,
        json!({"head": "h1", "state": "pending", "runs": [[1, 1]]}),
    );
    posted(
        &store,
        one,
        json!({
            "head": "h1", "state": "success", "forgiven": ["f1", "f2"], "main_commit": "m",
            "main_failing": [{}], "runner_seconds": [[1, 1, 3600], [2, 1, 1800]],
            "runs": [[1, 1], [2, 1]], "failures": failures(json!([{}, {}]), json!([]))
        }),
    );
    store
        .append_event(one, "merge.done", &json!({"pr": 1, "commit": "c1"}))
        .unwrap();
    // A head whose build failed while main was red, and one that failed on
    // a green main.
    let two = ticket(&store, "two", &[]).id;
    posted(
        &store,
        two,
        json!({
            "head": "h2", "state": "failure", "main_commit": "m", "main_failing": [{}],
            "runs": [[3, 1]],
            "failures": failures(json!([]), json!(["yard/build ended failure"]))
        }),
    );
    posted(
        &store,
        two,
        json!({
            "head": "h3", "state": "failure", "main_commit": "m", "main_failing": [],
            "runs": [[4, 1]], "failures": failures(json!([{}]), json!([]))
        }),
    );
    // A build failure while main is red on a build job only: no failing test
    // on main, yet main is red.
    posted(
        &store,
        two,
        json!({
            "head": "h6", "state": "failure", "main_commit": "m", "main_failing": [],
            "main_red": true, "runs": [[7, 1]],
            "failures": failures(json!([]), json!(["yard/clippy ended failure"]))
        }),
    );
    // A build failure on a green main, and one that never read main.
    posted(
        &store,
        two,
        json!({
            "head": "h4", "state": "failure", "main_commit": "m", "main_failing": [],
            "main_red": false,
            "runs": [[5, 1]], "failures": failures(json!([]), json!(["yard/build ended failure"]))
        }),
    );
    posted(
        &store,
        two,
        json!({
            "head": "h5", "state": "failure", "runs": [[6, 1]],
            "failures": failures(json!([{}]), json!([]))
        }),
    );
    store.record_masked(one, 1, "f1", "t-3 merged").unwrap();
    clock.advance(Duration::from_secs(60));
    let until = store.now();
    clock.advance(Duration::from_secs(60));
    store.record_masked(one, 1, "f2", "t-3 merged").unwrap();

    let measures = store.verdict_measures(REPO, since, until).unwrap();
    assert_eq!(
        measures,
        VerdictMeasures {
            failed_while_red: 3,
            forgiven_only: 1,
            other_job: 2,
            failed_while_green: 2,
            other_job_green: 1,
            merged: 1,
            runs: 2,
            runner_seconds: 5400,
            forgiven: 2,
            masked: 1,
        }
    );
    assert!((measures.runner_hours() - 1.5).abs() < 1e-9);
}
