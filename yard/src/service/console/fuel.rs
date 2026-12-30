//! `GET /api/system` `quota[]` (`docs/design/console-api.md`, System,
//! "Fuel"): each subscription's percent left, its reset, its burn rate and
//! what is projected at the reset, by service and then the limit's length.
//! The read only informs: nothing here writes a post, an alert or a needs-you
//! row.

use serde_json::{Value, json};

use crate::store::{Store, StoreError};

/// One entry per subscription the feed lists: `name`, `service` and `limit`
/// (its names for a reader), `left`, `reset` (in
/// words), `resets_at`, `rate_per_day` (points a day, to one decimal),
/// `at_reset` and `runs_out_at`.
pub(crate) fn quota(store: &Store) -> Result<Value, StoreError> {
    let now = store.now();
    let rows: Vec<Value> = store
        .fuel()?
        .into_iter()
        .filter(|fuel| fuel.visible_in_system())
        .map(|fuel| {
            json!({
                "name": fuel.name(),
                "service": fuel.service,
                "limit": fuel.limit,
                "left": fuel.left,
                // The offset in force then, which names the day it resets.
                "reset": crate::store::reset_words(
                    now,
                    fuel.resets_at,
                    fuel.resets_at.map_or(0, |at| store.utc_offset_ms(at)),
                ),
                "resets_at": fuel.resets_at.map(|at| at.0),
                "rate_per_day": fuel.rate_per_day.map(|rate| (rate * 10.0).round() / 10.0),
                "at_reset": fuel.at_reset,
                "runs_out_at": fuel.runs_out_at.map(|at| at.0),
            })
        })
        .collect();
    Ok(Value::Array(rows))
}
