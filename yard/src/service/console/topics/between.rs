//! `GET /api/topics?between=roles` (console-api.md, Read endpoints,
//! `GET /api/topics`): a page of the threads between roles as thread rows.
//! Which threads and their order are the store's
//! ([`Store::between_roles`]), which `yard topic list --between roles`
//! reads too. Edit for what a row of this read holds.

use serde_json::{Value, json};

use super::{Thread, thread_summary};
use crate::store::{Store, StoreError};

/// The page below `before`, a post id, as `{topics, next_before}`.
pub fn list(store: &Store, roles: &[&str], before: Option<i64>) -> Result<Value, StoreError> {
    let page = store.between_roles(roles, before)?;
    let topics = page
        .threads
        .iter()
        .map(|(root, _)| {
            let thread = Thread::read(store, store.topic(*root)?)?;
            thread_summary(store, roles, &thread)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({ "topics": topics, "next_before": page.next_before }))
}
