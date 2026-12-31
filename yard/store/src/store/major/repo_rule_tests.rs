//! A role's rule for its own repo stands without a second role (t-2112):
//! what a minor `repo` decision does, and what only a major one may.

use super::tests::{charter_diff, decision, headed, refusal, reply, roles_store, routed};
use crate::store::reach::tests::{REPO, repo_reach};
use crate::store::testing::{store, ticket};
use crate::store::{NewReach, Post, RepoDecisionState, Store, StoreError};

/// Surveyor's `repo` decision, posted on a ticket with `to` as `--to`.
fn rule(
    store: &Store,
    to: Option<&str>,
    major: bool,
    replaces: Option<i64>,
) -> Result<Post, StoreError> {
    let id = ticket(store, "subject", &[]).id;
    let asked = NewReach {
        major,
        replaces,
        ..repo_reach("docs/a.md")
    };
    headed(
        store,
        &decision("surveyor", to, Some(id), "Rule."),
        Some(&asked),
    )
}

fn state(store: &Store, id: i64) -> RepoDecisionState {
    let all = store.repo_decisions(None, None).unwrap();
    all.into_iter().find(|d| d.post.id == id).unwrap().state
}

fn live(store: &Store) -> Vec<i64> {
    let live = store.live_repo_decisions(REPO).unwrap();
    live.into_iter().map(|d| d.post.id).collect()
}

#[test]
fn a_minor_repo_decision_to_nobody_wakes_no_role_and_stands_at_once() {
    let store = roles_store();
    let old = rule(&store, None, false, None).unwrap();
    let before = store.activations(None, None).unwrap().len();
    let new = rule(&store, None, false, Some(old.id)).unwrap();
    assert_eq!(new.addressee, "");
    assert!(!new.decision.as_ref().unwrap().major);
    assert!(new.decision.as_ref().unwrap().doc_ticket.is_some());
    assert_eq!(store.activations(None, None).unwrap().len(), before);
    for role in ["flywheel", "switchyard"] {
        assert!(store.topic(new.id).unwrap().waiting_on(role).is_none());
    }
    assert_eq!(state(&store, new.id), RepoDecisionState::Pending);
    assert_eq!(state(&store, old.id), RepoDecisionState::Replaced);
    assert_eq!(live(&store), vec![new.id]);
    // A ticket decision still names who it is to.
    let id = ticket(&store, "other", &[]).id;
    let plain = decision("surveyor", None, Some(id), "Rule.");
    let asked = NewReach::default();
    assert!(headed(&store, &plain, Some(&asked)).is_err());
}

#[test]
fn a_major_repo_decision_waits_and_what_it_replaces_stays_live() {
    let store = roles_store();
    let old = rule(&store, None, false, None).unwrap();
    let new = rule(&store, Some("flywheel"), true, Some(old.id)).unwrap();
    assert!(new.decision.as_ref().unwrap().major);
    assert_eq!(state(&store, new.id), RepoDecisionState::Awaiting);
    assert_eq!(state(&store, old.id), RepoDecisionState::Pending);
    reply(&store, "flywheel", new.id, &format!("RATIFIED {}", new.id)).unwrap();
    assert_eq!(state(&store, new.id), RepoDecisionState::Pending);
    assert_eq!(state(&store, old.id), RepoDecisionState::Replaced);
}

#[test]
fn only_a_major_decision_replaces_a_major_one() {
    for (word, expected) in [
        (Some("RATIFIED"), RepoDecisionState::Pending),
        (None, RepoDecisionState::Awaiting),
        (Some("OBJECTION"), RepoDecisionState::Objected),
    ] {
        let store = roles_store();
        let old = rule(&store, Some("flywheel"), true, None).unwrap();
        if let Some(word) = word {
            reply(&store, "flywheel", old.id, &format!("{word} {}", old.id)).unwrap();
        }
        assert_eq!(state(&store, old.id), expected);
        for to in [None, Some("flywheel")] {
            let error = refusal(rule(&store, to, false, Some(old.id)));
            assert!(
                error.contains(&format!("P-{} is a major", old.id)),
                "{error}"
            );
            assert!(error.contains("add --major --to <role>"), "{error}");
        }
        assert_eq!(state(&store, old.id), expected);
        assert_eq!(store.repo_decisions(None, None).unwrap().len(), 1);
        rule(&store, Some("flywheel"), true, Some(old.id)).unwrap();
    }
}

#[test]
fn a_charter_diff_without_the_flag_does_not_replace_a_major_one() {
    let store = roles_store();
    let old = rule(&store, Some("flywheel"), true, None).unwrap();
    let id = ticket(&store, "diff", &[]).id;
    let new = decision(
        "surveyor",
        Some("switchyard"),
        Some(id),
        &charter_diff("flywheel.md"),
    );
    let asked = |major: bool| NewReach {
        major,
        replaces: Some(old.id),
        ..repo_reach("docs/a.md")
    };
    let error = refusal(headed(&store, &new, Some(&asked(false))));
    assert!(error.contains("add --major --to <role>"), "{error}");
    assert_eq!(state(&store, old.id), RepoDecisionState::Awaiting);
    headed(&store, &new, Some(&asked(true))).unwrap();
}

#[test]
fn a_charter_diff_is_major_without_the_flag() {
    let store = roles_store();
    let diff = headed(
        &store,
        &decision(
            "surveyor",
            Some("switchyard"),
            None,
            &charter_diff("flywheel.md"),
        ),
        None,
    )
    .unwrap();
    assert!(diff.decision.unwrap().major);
}

/// A decision stored major before the change keeps it: nothing migrates.
#[test]
fn a_stored_unratified_major_repo_decision_still_waits_when_reopened() {
    let path = crate::store::testing::temp_path("repo-rule.db");
    let _ = std::fs::remove_file(&path);
    let (_, clock) = store();
    let first = routed(Store::open(&path, clock.clone()).unwrap());
    let old = rule(&first, Some("flywheel"), true, None).unwrap();
    drop(first);
    let reopened = routed(Store::open(&path, clock).unwrap());
    assert!(reopened.post(old.id).unwrap().decision.unwrap().major);
    assert_eq!(state(&reopened, old.id), RepoDecisionState::Awaiting);
    drop(reopened);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}
