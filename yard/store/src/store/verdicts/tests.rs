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
    let (mut store, _clock) = store();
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

    for _ in 0..100 {
        store.append_event(merged, "padding", &json!({})).unwrap();
    }
    let operation = crate::store::testing::count_operation(&mut store);
    let found = store.verdicts_forgiven(REPO).unwrap();
    assert!(operation.taken().event_rows < 20);
    drop(operation);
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
