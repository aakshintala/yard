//! The frozen alert sweep's subject entries and per-alert reply instructions.
use super::*;

pub(super) fn entries(store: &Store, batch: i64) -> Result<Vec<String>, BriefError> {
    store
        .current_alert_batch_members(batch)?
        .into_iter()
        .map(|id| entry(store, id))
        .collect()
}

pub(super) fn entry(store: &Store, id: i64) -> Result<String, BriefError> {
    let post = store.post(id)?;
    let ticket = post
        .ticket
        .map_or_else(|| "No ticket".into(), |t| t.to_string());
    Ok(format!(
        "{ticket}\n{}",
        post_entry(&post, None, &Owners::default())
    ))
}

pub(super) const ASK: &str = "Act on each listed alert in its own thread with `yard post --reply-to <alert post id>`. Only that reply marks delivery; a general post or ticket action answers none. A reply does not resolve the alert. Once its cause ends, explicitly resolve a role-resolved alert with `yard resolve <alert post id> --by <role>`. Stop after handling the listed alerts; unanswered alerts wait for the next sweep, never retry this batch.";
