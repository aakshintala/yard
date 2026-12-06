//! Pause: launching's pause as stored, so a restarted `yardd` is still
//! paused (`docs/design/settings.md`, "Pause outlives a restart").

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::types::Timestamp;

/// A stored pause: who paused, why and since when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pause {
    pub by: String,
    pub reason: Option<String>,
    pub since: Timestamp,
}

impl Store {
    /// Store `pause`, replacing any pause stored before.
    pub fn set_pause(&self, pause: &Pause) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO pause (id, paused_by, reason, since) VALUES (1, ?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET paused_by = ?1, reason = ?2, since = ?3",
            params![pause.by, pause.reason, pause.since.0],
        )?;
        Ok(())
    }

    /// Forget the stored pause, if there is one.
    pub fn clear_pause(&self) -> Result<(), StoreError> {
        self.conn.execute("DELETE FROM pause", [])?;
        Ok(())
    }

    /// The stored pause, or `None` when launching is not paused.
    pub fn pause(&self) -> Result<Option<Pause>, StoreError> {
        let pause = self
            .conn
            .query_row(
                "SELECT paused_by, reason, since FROM pause WHERE id = 1",
                [],
                |row| {
                    Ok(Pause {
                        by: row.get(0)?,
                        reason: row.get(1)?,
                        since: Timestamp(row.get(2)?),
                    })
                },
            )
            .optional()?;
        Ok(pause)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    #[test]
    fn a_pause_is_kept_replaced_and_cleared() {
        let (store, _) = store();
        assert_eq!(store.pause().unwrap(), None);
        let first = Pause {
            by: "flywheel".to_string(),
            reason: Some("maintenance".to_string()),
            since: Timestamp(5),
        };
        store.set_pause(&first).unwrap();
        assert_eq!(store.pause().unwrap(), Some(first));
        let second = Pause {
            by: "owner".to_string(),
            reason: None,
            since: Timestamp(5),
        };
        store.set_pause(&second).unwrap();
        assert_eq!(store.pause().unwrap(), Some(second));
        store.clear_pause().unwrap();
        assert_eq!(store.pause().unwrap(), None);
    }
}
