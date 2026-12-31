//! Yard-facing store scenarios. Edit for integration coverage, not SQL invariants.

use crate::store::{NewPost, OWNER, PostKind, testing::store};

fn post(sender: &str, addressee: &str, kind: PostKind, body: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(addressee.to_string()),
        kind,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
    }
}

#[test]
fn thread_list_reads_running_activations_once() {
    use rusqlite::hooks::{AuthAction, Authorization};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let (mut store, _) = store();
    for _ in 0..3 {
        store
            .new_post(&post(OWNER, "flywheel", PostKind::Post, "Root"))
            .unwrap();
        store
            .new_post(&post("flywheel", OWNER, PostKind::Question, "Question"))
            .unwrap();
        store
            .new_post(&post(
                "flywheel",
                "switchyard",
                PostKind::Post,
                "Between roles",
            ))
            .unwrap();
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    crate::store::testing::connection_mut(&mut store)
        .authorizer(Some(move |context: rusqlite::hooks::AuthContext<'_>| {
            if let AuthAction::Read {
                table_name: "activations",
                column_name: "state",
            } = context.action
            {
                counted.fetch_add(1, Ordering::SeqCst);
            }
            Authorization::Allow
        }))
        .unwrap();
    store.running_activations().unwrap();
    let one_read = reads.swap(0, Ordering::SeqCst);
    assert!(one_read > 0);
    use crate::service::console::topics::{self, Query};
    let roles = &["flywheel", "switchyard"];
    type Request<'a> = (&'a str, Box<dyn Fn() -> serde_json::Value + 'a>);
    let requests: [Request<'_>; 5] = [
        (
            "topics",
            Box::new(|| topics::list(&store, roles, &Query::parse("").unwrap()).unwrap()),
        ),
        (
            "between",
            Box::new(|| {
                topics::list(&store, roles, &Query::parse("between=roles").unwrap()).unwrap()
            }),
        ),
        (
            "inbox",
            Box::new(|| topics::inbox::inbox(&store, roles).unwrap()),
        ),
        (
            "recent",
            Box::new(|| topics::recent::recent(&store, roles, None).unwrap()),
        ),
        ("needs-you", Box::new(|| topics::needs_you(&store).unwrap())),
    ];
    for (name, request) in requests {
        let page = request();
        let rows = if name == "inbox" {
            &page["needs"]
        } else {
            &page["topics"]
        };
        assert!(rows.as_array().unwrap().len() >= 3, "{name}: {page}");
        assert_eq!(reads.swap(0, Ordering::SeqCst), one_read, "{name}");
    }
}
