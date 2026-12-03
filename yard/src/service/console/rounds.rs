//! `GET /api/rounds?days=<n>` (`docs/design/review-rounds.md`, section 1e):
//! so far the figure `docs/design/descriptions.md` section 3 asks of it,
//! `description_notes`, the missing-part notes sent over the window, counted
//! per filer as the ticket stores it.

use serde_json::{Value, json};

use crate::store::{Store, StoreError};
use crate::types::Timestamp;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Days of the window when the request gives none, and the most it may ask.
const DEFAULT_DAYS: i64 = 7;
const MAX_DAYS: i64 = 90;

/// The window in days from a query string; `None` for a `days` that is not a
/// whole number from 1 to 90.
pub fn days(query: &str) -> Option<i64> {
    let mut days = DEFAULT_DAYS;
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        if let Some(("days", value)) = pair.split_once('=') {
            days = value.parse().ok().filter(|n| (1..=MAX_DAYS).contains(n))?;
        }
    }
    Some(days)
}

/// `GET /api/rounds` over the last `days` days: `description_notes[]`, each
/// `{filer, notes}`, most notes first.
pub fn report(store: &Store, days: i64) -> Result<Value, StoreError> {
    let since = Timestamp(store.now().0.saturating_sub(days * DAY_MS));
    let notes: Vec<Value> = store
        .description_notes(since)?
        .into_iter()
        .map(|(filer, notes)| json!({ "filer": filer, "notes": notes }))
        .collect();
    Ok(json!({ "description_notes": notes }))
}
