//! The stored values of `yard set` and `setting.ignored`
//! (`docs/design/settings.md`, "`yard set`"). `setting.ignored` has no
//! ticket, so it is a row of the append-only `audit` record whose `subject`
//! is {`key`, `reason`}.

use rusqlite::{OptionalExtension, params};
use serde_json::json;

use super::{Store, StoreError};

/// The `audit` action of a stored value that was not used.
pub const SETTING_IGNORED: &str = "setting.ignored";

/// One stored value: its key, its TOML text and the reason it is ignored,
/// when it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSetting {
    pub key: String,
    pub value: String,
    pub ignored: Option<String>,
}

impl Store {
    /// Store `value` (TOML text) for `key`, set `by` for `why`, in force
    /// again if it had been ignored.
    pub fn store_setting(
        &self,
        key: &str,
        value: &str,
        by: &str,
        why: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO settings (key, value, set_by, why, at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(key) DO UPDATE SET value = ?2, set_by = ?3, why = ?4, at = ?5,
                 ignored = NULL",
            params![key, value, by, why, self.now().0],
        )?;
        Ok(())
    }

    /// Every stored value, by key.
    pub fn stored_settings(&self) -> Result<Vec<StoredSetting>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT key, value, ignored FROM settings ORDER BY key")?;
        let rows = statement.query_map([], |row| {
            Ok(StoredSetting {
                key: row.get(0)?,
                value: row.get(1)?,
                ignored: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Mark the value of `key` ignored for `reason`, and append
    /// `setting.ignored`, once: a value already ignored for the same reason
    /// appends nothing.
    pub fn ignore_setting(&self, key: &str, reason: &str) -> Result<(), StoreError> {
        let before: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT ignored FROM settings WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        if before.is_none() || before.flatten().as_deref() == Some(reason) {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE settings SET ignored = ?2 WHERE key = ?1",
            params![key, reason],
        )?;
        let subject = json!({ "key": key, "reason": reason });
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES ('yardd', ?1, ?2, ?3)",
            params![SETTING_IGNORED, subject.to_string(), self.now().0],
        )?;
        Ok(())
    }

    /// Every `setting.ignored`, oldest first, as its payload.
    pub fn settings_ignored(&self) -> Result<Vec<serde_json::Value>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT subject FROM audit WHERE action = ?1 ORDER BY seq")?;
        let rows = statement.query_map([SETTING_IGNORED], |row| row.get::<_, String>(0))?;
        let mut ignored = Vec::new();
        for subject in rows {
            ignored.push(serde_json::from_str(&subject?).unwrap_or_default());
        }
        Ok(ignored)
    }
}
