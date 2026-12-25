//! What the run before a repo's status note is asked, and the lead of the
//! parks and repeats it is given (`docs/design/roles.md`, section 3, "The
//! status note"). The list is `store/status_notes/prep.rs`.
use super::*;

pub(super) fn lead(store: &Store, id: i64) -> Result<String, BriefError> {
    let repo = store.status_prep(id)?.repo;
    Ok(format!(
        "Before the status note of {repo}: the parks you take, and the tickets that stopped or \
         failed the same way twice or more. None listed: nothing is left to handle.\n\n"
    ))
}

pub(super) const LEFT_OUT: &str = "parks and repeats left out: this brief had no room for them";

pub(super) const ASK: &str = "Handle each item listed above. The repo's status note is queued when this run ends and says what you did; do not write it.\n\nPark: act on it (unpark, answer, settle, place, hold or close). Leave it when the owner chose it or it waits on something recorded.\n\nRepeat: read the logs, find the cause, and fix it by a ruling or a new ticket.\n\nFor each, leave one journal line that opens with the ticket's id: the cause, what you did, or why you left it. Post nothing to the owner except a question only they can answer. Stop once each item is handled or left.";
