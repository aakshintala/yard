use std::sync::Arc;

use serde_json::json;

use super::{FindSource, NewFind};
use crate::store::Store;
use crate::values::clock::fake::FakeClock;
use crate::values::ids::Timestamp;

/// Each call is the one tool call of its own activation's session log, after
/// a find by that activation, which has no harness session id.
#[test]
fn a_source_is_read_again_by_a_call_that_opens_it() {
    let store = Store::in_memory(Arc::new(FakeClock::new(Timestamp(1000)))).unwrap();
    let shell = |line: &str| ("Bash", json!({ "command": line }));
    let cases = [
        ("t-7", shell("yard ticket show 7"), true),
        ("t-7", shell("yard ticket show --short t-7"), true),
        ("t-7", shell("yard read --ticket 7"), true),
        ("t-7", shell("yard ticket show 70"), false),
        ("t-7", shell("yard post --ticket 7"), false),
        ("t-7", shell("yard read --id 7"), false),
        ("t-7", shell("yard find 'what is in t-7?'"), false),
        ("post:12", shell("yard read --id 12"), true),
        ("post:12", shell("yard read --id 120"), false),
        (
            "src/a.rs:4",
            ("Read", json!({"file_path": "/w/src/a.rs"})),
            true,
        ),
        (
            "src/a.rs:4",
            ("grep", json!({"pattern": "N", "path": "src/a.rs"})),
            true,
        ),
        (
            "src/a.rs:4",
            shell("cd /w && sed -n '1,4p' src/a.rs | wc -l"),
            true,
        ),
        ("src/a.rs:4", shell("bash -lc 'cat src/a.rs'"), true),
        ("src/a.rs:4", shell("rg -n -A 2 N src/a.rs"), true),
        ("src/a.rs:4", shell("git show origin/main:src/a.rs"), true),
        ("src/a.rs:4", shell("echo src/a.rs"), false),
        ("src/a.rs:4", shell("rg -n src/a.rs docs"), false),
        ("src/a.rs:4", shell("cat b.rs > src/a.rs"), false),
        (
            "src/a.rs:4",
            ("Grep", json!({"pattern": "src/a.rs"})),
            false,
        ),
        (
            "src/a.rs:4",
            ("Edit", json!({"file_path": "/w/src/a.rs"})),
            false,
        ),
    ];
    for (n, (reference, (tool, input), read)) in (1_i64..).zip(cases) {
        let job = format!("t-0-activation-5-{n}");
        store
            .conn
            .execute(
                "INSERT INTO activations (id, role, subject_kind, state, key, queued_at)
                 VALUES (?1, 'surveyor', 'post', 'queued', ?2, 0)",
                rusqlite::params![n, job],
            )
            .unwrap();
        let call = json!({"kind": "tool", "at": 2000, "name": tool, "text": input.to_string()});
        store.log_append(&job, 0, &[call]).unwrap();
        store
            .record_find(&NewFind {
                session: None,
                activation: Some(n),
                ticket: None,
                repo: None,
                question: "q".to_string(),
                answer: "a".to_string(),
                cost_micro_usd: None,
                ms: 1,
                sources: vec![FindSource {
                    reference: reference.to_string(),
                    quote: "x".to_string(),
                }],
            })
            .unwrap();
        let find = &store.finds(1).unwrap()[0];
        assert_eq!(find.reread, Some(read), "{reference} {input}");
    }
}
