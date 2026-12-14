//! `charter.changed`: the record of each `yard role charter apply`
//! (`docs/design/roles.md`, section 1). It has no ticket, so it is a row of
//! the append-only `audit` record, whose `subject` is {`role`, `by`,
//! `decision`, `bytes`, `old`}: `bytes` the charter's new size and `old`
//! its text before.

use serde_json::json;

use crate::store::{Store, StoreError};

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

    /// Whether a `charter.changed` names decision `decision`: a decision
    /// changes a charter once.
    pub fn charter_applied(&self, decision: i64) -> Result<bool, StoreError> {
        Ok(self
            .charter_changes()?
            .iter()
            .any(|change| change["decision"] == decision))
    }

    /// Change a charter from `old` to `new`: the record of it in a
    /// transaction, `write` of `new`, and only then the commit. When the
    /// write or the commit fails the old text is written back and nothing
    /// is recorded, so a charter is changed only with its record.
    pub fn apply_charter_change(
        &self,
        role: &str,
        by: &str,
        decision: i64,
        old: &str,
        new: &str,
        write: impl Fn(&str) -> std::io::Result<()>,
    ) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        self.record_charter_changed(role, by, decision, new.len(), old)?;
        let failed = |why: String| StoreError::Board(format!("the charter was not changed: {why}"));
        write(new).map_err(|error| failed(error.to_string()))?;
        if let Err(error) = tx.commit() {
            return Err(match write(old) {
                Ok(()) => failed(error.to_string()),
                Err(restore) => StoreError::Board(format!(
                    "the charter changed but its record did not commit ({error}), and the \
                     old text could not be put back ({restore}): the charter file holds the \
                     text of P-{decision}'s change with no record of it"
                )),
            });
        }
        Ok(())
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

#[cfg(test)]
mod tests {
    use crate::store::testing::store;

    #[test]
    fn a_failed_write_records_nothing_and_a_good_one_records_once() {
        let (store, _) = store();
        let fail = |_: &str| Err(std::io::Error::other("disk full"));
        let error = store
            .apply_charter_change("flywheel", "surveyor", 7, "old", "new", fail)
            .unwrap_err();
        assert!(error.to_string().contains("disk full"), "{error}");
        assert!(store.charter_changes().unwrap().is_empty());
        assert!(!store.charter_applied(7).unwrap());
        store
            .apply_charter_change("flywheel", "surveyor", 7, "old", "new", |_| Ok(()))
            .unwrap();
        assert!(store.charter_applied(7).unwrap());
        assert_eq!(store.charter_changes().unwrap().len(), 1);
    }
}
