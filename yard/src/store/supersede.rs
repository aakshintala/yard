//! Closing findings a later review of one head and node supersedes
//! (review-rounds.md, section 1i).

use rusqlite::params;
use serde_json::Value;

use super::reviews::{FindingState, ReviewKind};
use super::{StoreError, text};
use crate::types::{CommitSha, FindingId};

/// One `review.done`: its kind, node, head and the findings it raised.
pub(super) type Raised = (ReviewKind, String, CommitSha, Vec<FindingId>);

/// The review a `review.done` event row records, when it parses as one.
pub(super) fn review_of(name: &str, payload: &Value) -> Option<Raised> {
    use crate::conductor::Event;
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
            node.unwrap_or_else(|| crate::conductor::default_review_node(kind).to_string()),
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

/// Migration data step: apply the supersession rule to the reviews already
/// recorded, in each ticket's event order, so findings an earlier retried
/// review left open close as the fold already treats them.
pub(super) fn supersede_history(tx: &rusqlite::Transaction<'_>) -> Result<(), StoreError> {
    let mut statement = tx.prepare(
        "SELECT ticket_id, name, payload FROM events WHERE name LIKE 'review.%' ORDER BY seq",
    )?;
    let rows: Vec<(i64, String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    drop(statement);
    let mut seen: std::collections::HashMap<i64, Vec<Raised>> = std::collections::HashMap::new();
    for (ticket, name, payload) in rows {
        let Ok(payload) = serde_json::from_str::<Value>(&payload) else {
            continue;
        };
        let Some(now) = review_of(&name, &payload) else {
            continue;
        };
        let earlier = seen.entry(ticket).or_default();
        close_superseded(tx, earlier, &now)?;
        earlier.push(now);
    }
    Ok(())
}
