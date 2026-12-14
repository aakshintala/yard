//! `charter.changed`: the record of each `yard role charter apply`
//! (`docs/design/roles.md`, section 1). It has no ticket, so it is a row of
//! the append-only `audit` record, whose `subject` is {`role`, `by`,
//! `decision`, `bytes`, `old`}: `bytes` the charter's new size and `old`
//! its text before.

use serde_json::json;

use super::{Store, StoreError};

/// The `audit` action of `yard role charter apply`.
pub const CHARTER_CHANGED: &str = "charter.changed";

impl Store {
    /// The role that ratified decision `decision`: the sender of the first
    /// reply in its topic whose verdict is `ratified`; `None` while none is.
    pub fn ratifier_of(&self, decision: i64) -> Result<Option<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT sender FROM posts WHERE topic = ?1 AND verdict = 'ratified'
             ORDER BY id LIMIT 1",
        )?;
        let mut rows = statement.query_map([decision], |row| row.get::<_, String>(0))?;
        Ok(rows.next().transpose()?)
    }

    /// Append `charter.changed` for `role`'s charter, changed by `by` under
    /// `decision` to `bytes` bytes from `old`.
    pub fn record_charter_changed(
        &self,
        role: &str,
        by: &str,
        decision: i64,
        bytes: usize,
        old: &str,
    ) -> Result<(), StoreError> {
        let subject = json!({
            "role": role,
            "by": by,
            "decision": decision,
            "bytes": bytes,
            "old": old,
        });
        self.record(by, CHARTER_CHANGED, &subject)
    }

    /// Every `charter.changed`, oldest first, as its payload.
    pub fn charter_changes(&self) -> Result<Vec<serde_json::Value>, StoreError> {
        self.audit_payloads(CHARTER_CHANGED)
    }
}

#[cfg(test)]
impl Store {
    /// Make `sender` the sender of post `post`, as no command would: a
    /// ratification by a role the store refuses as ratifier.
    pub(crate) fn set_sender(&self, post: i64, sender: &str) {
        self.conn
            .execute(
                "UPDATE posts SET sender = ?2 WHERE id = ?1",
                rusqlite::params![post, sender],
            )
            .unwrap();
    }
}
