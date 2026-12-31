//! `charter.changed`: the record of each `yard role charter apply`
//! (`docs/design/roles.md`, section 1). It has no ticket, so it is a row of
//! the append-only `audit` record, whose `subject` is {`role`, `by`,
//! `decision`, `bytes`, `old`}: `bytes` the charter's new size and `old`
//! its text before. The file is replaced between two records: `charter.applying`
//! {`role`, `by`, `decision`, `old`, `new`} first, so an apply cut short after
//! the replacement is finished by the next, and `charter.changed` once the file
//! holds the new text.

use serde_json::json;

use crate::store::{Store, StoreError};

/// The `audit` action of `yard role charter apply`.
pub const CHARTER_CHANGED: &str = "charter.changed";

/// The `audit` action written before the charter file is replaced.
const CHARTER_APPLYING: &str = "charter.applying";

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

    /// Append `charter.applying`: the change of `role`'s charter from `old`
    /// to `new` under `decision`, committed before the file is replaced, so
    /// that an apply cut short after the replacement can be finished.
    pub fn record_charter_applying(
        &self,
        role: &str,
        by: &str,
        decision: i64,
        old: &str,
        new: &str,
    ) -> Result<(), StoreError> {
        let subject = json!({
            "role": role,
            "by": by,
            "decision": decision,
            "old": old,
            "new": new,
        });
        self.record(by, CHARTER_APPLYING, &subject)
    }

    /// The `old` and `new` text of the newest `charter.applying` for
    /// `decision`: what a cut short apply was replacing, and with what.
    pub fn charter_applying(&self, decision: i64) -> Result<Option<(String, String)>, StoreError> {
        let text = |change: &serde_json::Value, key: &str| change[key].as_str().map(str::to_string);
        Ok(self
            .audit_payloads(CHARTER_APPLYING)?
            .iter()
            .rev()
            .find(|change| change["decision"] == decision)
            .and_then(|change| Some((text(change, "old")?, text(change, "new")?))))
    }

    /// Append `charter.changed` for `role`'s charter, changed by `by` under
    /// `decision` to `bytes` bytes from `old`, once the file holds the new
    /// text.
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

    /// Whether a `charter.changed` names decision `decision`: a decision
    /// changes a charter once.
    pub fn charter_applied(&self, decision: i64) -> Result<bool, StoreError> {
        Ok(self
            .charter_changes()?
            .iter()
            .any(|change| change["decision"] == decision))
    }

    /// Every `charter.changed`, oldest first, as its payload.
    pub fn charter_changes(&self) -> Result<Vec<serde_json::Value>, StoreError> {
        self.audit_payloads(CHARTER_CHANGED)
    }
}

#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
impl Store {
    /// Make `sender` the sender of post `post`, as no command would: a
    /// ratification by a role the store refuses as ratifier.
    pub fn set_sender(&self, post: i64, sender: &str) {
        self.conn
            .execute(
                "UPDATE posts SET sender = ?2 WHERE id = ?1",
                rusqlite::params![post, sender],
            )
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use crate::store::testing::store;

    #[test]
    fn an_intent_is_found_by_its_decision_and_changed_is_recorded_once_written() {
        let (store, _) = store();
        assert!(store.charter_applying(7).unwrap().is_none());
        store
            .record_charter_applying("flywheel", "surveyor", 7, "old", "new")
            .unwrap();
        store
            .record_charter_applying("flywheel", "surveyor", 7, "old2", "new2")
            .unwrap();
        assert_eq!(
            store.charter_applying(7).unwrap(),
            Some(("old2".to_string(), "new2".to_string()))
        );
        assert!(store.charter_applying(8).unwrap().is_none());
        // An intent alone is not a change: the decision may be applied.
        assert!(!store.charter_applied(7).unwrap());
        store
            .record_charter_changed("flywheel", "surveyor", 7, 4, "old2")
            .unwrap();
        assert!(store.charter_applied(7).unwrap());
        assert_eq!(store.charter_changes().unwrap().len(), 1);
    }
}
