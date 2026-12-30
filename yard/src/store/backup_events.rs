//! The off-host push's record (contracts.md, the store, "Off-host push"):
//! one `backup_pushed` event per destination per push, in `backup_events`.
//!
//! Holds: Copy names, compressing and unpacking; the `backup_pushed` events.
//!
//! Edit it for: A copy's format or name; what a push records.

use rusqlite::params;
use serde_json::json;

use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// One destination's push of one copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupPushed {
    /// The destination as `[service] backup_push` names it.
    pub destination: String,
    /// The copy's file name, `yard-<ms>.db.zst`.
    pub(crate) file: String,
    pub ok: bool,
    /// Why it failed; `None` when it worked.
    pub(crate) error: Option<String>,
    /// When the push started.
    pub(crate) at: Timestamp,
    /// Whether this was the copy to `hourly/`, not the daily one.
    pub(crate) hourly: bool,
}

impl Store {
    /// Record one destination's push.
    pub(crate) fn record_backup_pushed(&self, pushed: &BackupPushed) -> Result<(), StoreError> {
        let payload = json!({
            "destination": pushed.destination,
            "file": pushed.file,
            "ok": pushed.ok,
            "error": pushed.error,
            "hourly": pushed.hourly,
        });
        self.conn.execute(
            "INSERT INTO backup_events (name, payload, at) VALUES ('backup_pushed', ?1, ?2)",
            params![payload.to_string(), pushed.at.0],
        )?;
        Ok(())
    }

    /// Every `backup_pushed` to one of `destinations`, oldest first.
    pub fn backup_pushes(&self, destinations: &[String]) -> Result<Vec<BackupPushed>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT json_extract(payload, '$.destination'), json_extract(payload, '$.file'),
                    json_extract(payload, '$.ok'), json_extract(payload, '$.error'), at,
                    json_extract(payload, '$.hourly')
               FROM backup_events WHERE name = 'backup_pushed' ORDER BY seq",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(BackupPushed {
                destination: row.get(0)?,
                file: row.get(1)?,
                ok: row.get::<_, i64>(2)? != 0,
                error: row.get(3)?,
                at: Timestamp(row.get(4)?),
                hourly: row.get::<_, Option<i64>>(5)? == Some(1),
            })
        })?;
        let mut pushes = Vec::new();
        for row in rows {
            let row = row?;
            if destinations.contains(&row.destination) {
                pushes.push(row);
            }
        }
        Ok(pushes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_reads_back_for_its_destination_only() {
        let (store, _) = crate::store::testing::store();
        let pushed = |destination: &str, ok: bool, at: i64| BackupPushed {
            destination: destination.into(),
            file: format!("yard-{at}.db.zst"),
            ok,
            error: (!ok).then(|| "refused".to_string()),
            at: Timestamp(at),
            hourly: false,
        };
        for row in [
            pushed("a", true, 1),
            pushed("b", false, 2),
            pushed("a", false, 3),
        ] {
            store.record_backup_pushed(&row).unwrap();
        }
        let read = store.backup_pushes(&["a".to_string()]).unwrap();
        assert_eq!(read, [pushed("a", true, 1), pushed("a", false, 3)]);
    }
}
