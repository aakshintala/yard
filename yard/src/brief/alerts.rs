//! The frozen alert sweep's subject entries and per-alert reply instructions.
use super::*;

pub(super) fn entries(store: &Store, batch: i64) -> Result<Vec<String>, BriefError> {
    store
        .current_alert_batch_members(batch)?
        .into_iter()
        .map(|id| {
            let post = store.post(id)?;
            let ticket = post
                .ticket
                .map_or_else(|| "No ticket".into(), |t| t.to_string());
            Ok(format!("{ticket}\n{}", post_entry(&post, None)))
        })
        .collect()
}

pub(super) const ASK: &str = "Act on each listed alert in its own thread with `yard post --reply-to <alert post id>`. A general post answers none. Replies mark delivery only: do not resolve a condition until its cause ends. Stop after handling the listed alerts; unanswered alerts wait for the next sweep, never retry this batch.";
