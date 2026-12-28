//! `GET /api/topics?between=roles` (console-api.md, Read endpoints,
//! `GET /api/topics`): a page of the threads between roles as thread rows.
//! Which threads and their order are the store's
//! ([`Store::between_roles`]), which `yard topic list --between roles`
//! reads too. Edit for what a row of this read holds.

use serde_json::{Value, json};

use super::{Query, Thread, thread_summary_with};
use crate::store::{BetweenFilter, Store, StoreError};

/// The page below `before`, a post id, as `{topics, next_before}`.
///
/// The other filters of the query combine with it, as they do for any read of
/// this endpoint, and apply before the page is cut. `state` and `all` do not
/// apply: these threads never close and the owner is not in them.
pub fn list(store: &Store, roles: &[&str], query: &Query) -> Result<Value, StoreError> {
    let keep = |thread: &Thread| {
        query
            .work
            .as_ref()
            .is_none_or(|slug| thread.work.as_ref().is_some_and(|work| work.slug == *slug))
            && (!query.general || thread.work.is_none())
            && (!query.needs || thread.owed())
            && query
                .role
                .as_ref()
                .is_none_or(|role| thread.subscribed(role))
            && query
                .ticket
                .is_none_or(|ticket| ticket.is_some() && thread.topic.root.ticket == ticket)
    };
    let mut threads = Vec::new();
    if query.ticket == Some(None) {
        return Ok(json!({ "topics": [], "next_before": null }));
    }
    let filter = BetweenFilter {
        before: query.before,
        work: query.work.as_deref(),
        role: query.role.as_deref(),
        ticket: query.ticket.flatten().map(|ticket| ticket.0),
        general: query.general,
        needs: query.needs,
    };
    let page = store.between_roles_filtered(roles, &filter, |root| {
        let thread = Thread::read(store, store.topic(root)?)?;
        let kept = keep(&thread);
        if kept {
            threads.push(thread);
        }
        Ok(kept)
    })?;
    let jobs = store.running_activations()?;
    let topics = threads
        .iter()
        .take(page.threads.len())
        .map(|thread| thread_summary_with(store, roles, thread, Some(&jobs)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({ "topics": topics, "next_before": page.next_before }))
}
