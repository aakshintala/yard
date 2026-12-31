//! Closing findings a later review of one head and node supersedes
//! (review-rounds.md, section 1i).

use rusqlite::params;
use serde_json::Value;

use super::reviews::{FindingState, ReviewKind};
use super::{StoreError, text};
use crate::values::ids::{CommitSha, FindingId};

/// One `review.done`: its kind, node, head and the findings it raised.
pub(super) type Raised = (ReviewKind, String, CommitSha, Vec<FindingId>);

/// The review a `review.done` event row records, when it parses as one.
pub(super) fn review_of(name: &str, payload: &Value) -> Option<Raised> {
    use crate::values::event::Event;
    let row = serde_json::json!({ "name": name, "payload": payload });
    match serde_json::from_value::<Event>(row).ok()? {
        Event::Reviewed {
            kind,
            node,
            commit,
            findings,
            ..
        } => Some((
            kind,
            node.unwrap_or_else(|| crate::values::event::default_review_node(kind).to_string()),
            commit,
            findings,
        )),
        _ => None,
    }
}

/// Set to `superseded` each still-open finding the newest of `earlier` with
/// `now`'s kind, node and head raised that `now` did not.
pub(super) fn close_superseded(
    conn: &rusqlite::Connection,
    earlier: &[Raised],
    now: &Raised,
) -> Result<(), StoreError> {
    let (kind, node, commit, findings) = now;
    let Some((.., raised)) = earlier
        .iter()
        .rfind(|(k, n, at, _)| k == kind && n == node && at == commit)
    else {
        return Ok(());
    };
    let (open, superseded) = (text(&FindingState::Open)?, text(&FindingState::Superseded)?);
    for id in raised.iter().filter(|id| !findings.contains(id)) {
        conn.execute(
            "UPDATE findings SET state = ?2 WHERE id = ?1 AND state = ?3",
            params![id.0, superseded, open],
        )?;
    }
    Ok(())
}
