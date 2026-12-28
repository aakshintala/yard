//! The owner's threads by newest post: a bounded seek of `recent_keys`,
//! which triggers keep (migration `202612261200_recent_keys`;
//! console-api.md, Read endpoints).
//!
//! Holds: the lookup only. It marks nothing read and counts nothing.
//!
//! Edit it for: how a page of latest activity is found.

use rusqlite::params;

use super::super::{Store, StoreError};

impl Store {
    /// At most `limit` threads of the owner's, as `(root, newest post)`,
    /// latest first, whose newest post is older than `before`.
    pub(crate) fn recent_threads(
        &self,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Vec<(i64, i64)>, StoreError> {
        Ok(self
            .conn
            .prepare_cached(PAGE)?
            .query_map(params![before.unwrap_or(i64::MAX), limit as i64], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?)
    }
}

const PAGE: &str =
    "SELECT root, last_id FROM recent_keys WHERE last_id < ?1 ORDER BY last_id DESC LIMIT ?2";

#[cfg(test)]
#[path = "recent_tests.rs"]
mod tests;
