//! Repository decisions across dispatcher parks and splits. Edit for this scenario.
use serde_json::{Value, json};
fn slice(title: &str) -> Value {
    let body = "## Problem\n\nIt breaks.\n\n## After this\n\nIt works.";
    json!({"title": title, "body": body, "leaves": "main green"})
}

/// t-2189: the parent's `repo` decision goes to the slice naming its
/// post id, else its document, else the last one; its text and
/// ratification stay, and that slice's merge records it.
#[test]
fn split_keeps_repo_decision_pending_on_last_slice() {
    use crate::store::testing::{REPO, decision, repo_reach, store, ticket};
    use crate::store::{NewPost, PostKind};
    use crate::store::{NewReach, RepoDecisionState};

    // What the first two slices' bodies add, and the heir's place. `{id}`
    // is the decision's post id; `{id}0` is another post's.
    let cases = [
        (["Edit docs/rules.md.", "Carry out {id}."], 1),
        (["Carry out {id}0.", "Edit `docs/rules.md`."], 1),
        (["Edit docs/rules.md.", "Edit docs/rules.md."], 0),
        (["Edit yard/docs/rules.md.", "Carry out {id}0."], 2),
    ];
    for (says, heir) in cases {
        let (store, _) = store();
        let parent = ticket(&store, "parent", &[]).id;
        let asked = NewReach {
            doc_ticket: Some(parent),
            major: true,
            ..repo_reach("docs/rules.md")
        };
        let post = store
            .new_post_reaching(&decision(Some(parent), "Keep the rule."), Some(&asked))
            .unwrap();
        // A second rule of the parent's, which no slice names.
        let unnamed = NewReach {
            doc_ticket: Some(parent),
            ..repo_reach("docs/other.md")
        };
        let other = store
            .new_post_reaching(&decision(Some(parent), "And this one."), Some(&unnamed))
            .unwrap();
        let id = format!("P-{}", post.id);
        store
            .new_post(&NewPost {
                sender: "flywheel".to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(post.id),
                body: format!("RATIFIED {id}"),
            })
            .unwrap();
        let found = || {
            let all = store.repo_decisions(None, None).unwrap();
            all.into_iter().find(|d| d.post.id == post.id).unwrap()
        };
        let before = found();
        assert_eq!(before.state, RepoDecisionState::Pending);
        crate::dispatcher::park_here(
            &store,
            parent,
            crate::conductor::ParkReason::TooBig,
            "split needed".into(),
        )
        .unwrap();
        let mut slices = [slice("first"), slice("second"), slice("third")];
        for (slice, says) in slices.iter_mut().zip(says) {
            let body = slice["body"].as_str().unwrap();
            slice["body"] = json!(format!("{body}\n\n{}", says.replace("{id}", &id)));
        }
        let filed = store
            .split_by_hand(parent, "admin", &json!(slices))
            .unwrap();
        store.close_ticket(parent).unwrap();

        let mut expected = before.clone();
        expected.post.decision.as_mut().unwrap().doc_ticket = Some(filed[heir]);
        assert_eq!(found(), expected, "{says:?}");
        let moved = store.post(other.id).unwrap().decision.unwrap().doc_ticket;
        assert_eq!(moved, Some(filed[2]), "{says:?}");

        store
            .append_event(filed[heir], "merge.done", &json!({}))
            .unwrap();
        assert_eq!(found().state, RepoDecisionState::Recorded);
        store
            .append_event(filed[2], "merge.done", &json!({}))
            .unwrap();
        assert!(store.live_repo_decisions(REPO).unwrap().is_empty());
    }
}
