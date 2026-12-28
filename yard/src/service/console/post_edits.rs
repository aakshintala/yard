//! The board's post edit request and history read. Console writes use the
//! owner's session; reads use the same reader gate as thread reads.

use serde::Deserialize;
use serde_json::Value;

use crate::store::{Store, StoreError};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    pub(crate) text: String,
    pub(crate) at: i64,
}

/// The id of `GET /api/posts/{id}/history`, with no extra path segments.
pub(super) fn history_id(path: &str) -> Option<i64> {
    path.strip_prefix("/api/posts/")?
        .strip_suffix("/history")?
        .parse()
        .ok()
}

pub(super) fn history(store: &Store, id: i64) -> Result<Option<Value>, StoreError> {
    match store.post_history(id) {
        Ok(history) => Ok(Some(serde_json::to_value(history)?)),
        Err(StoreError::NoPost(_)) => Ok(None),
        Err(error) => Err(error),
    }
}
