//! Yard-facing store scenarios. Edit for integration coverage, not SQL invariants.

use crate::store::{Pause, testing::store};
use crate::types::Timestamp;

/// A restarted `yardd` takes both pauses up from the store, each as it
/// was kept, and a repo's holds launching with the global one off.
#[test]
fn a_fresh_state_restores_the_global_and_repo_pauses_from_the_store() {
    let (store, _) = store();
    let repo_pause = Pause {
        by: "owner".to_string(),
        reason: Some("backing out".to_string()),
        since: Timestamp(7),
    };
    store.set_repo_pause("acme/a", &repo_pause).unwrap();
    let mut state = crate::service::State::default();
    state.restore_pause(&store).unwrap();
    assert!(!state.paused, "the global pause was never set");
    assert_eq!(state.paused_repos["acme/a"], repo_pause);
    assert!(state.launch_paused("acme/a"));
    assert!(!state.launch_paused("acme/b"));
    let global = Pause {
        by: "admin".to_string(),
        reason: Some("maintenance".to_string()),
        since: Timestamp(9),
    };
    store.set_pause(&global).unwrap();
    let mut state = crate::service::State::default();
    state.restore_pause(&store).unwrap();
    assert!(state.paused);
    assert_eq!(state.paused_repos["acme/a"], repo_pause);
}
