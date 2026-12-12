//! `config.reloaded`: the record of each `yard config reload`
//! (`docs/design/settings.md`, "`yard config reload`"). It has no ticket, so
//! it is a row of the append-only `audit` record, whose `subject` is the
//! JSON object {`by`, `changed`}: the key names that differ, never their
//! values.

use rusqlite::params;
use serde_json::json;

use super::{Store, StoreError};

/// The `audit` action of a reload.
pub const CONFIG_RELOADED: &str = "config.reloaded";

impl Store {
    /// Append `config.reloaded` for a reload `by` ran that changed the keys
    /// `changed`.
    pub fn record_config_reloaded(&self, by: &str, changed: &[String]) -> Result<(), StoreError> {
        let subject = json!({ "by": by, "changed": changed });
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![by, CONFIG_RELOADED, subject.to_string(), self.now().0],
        )?;
        Ok(())
    }

    /// Every `config.reloaded`, oldest first, as its payload.
    pub fn config_reloads(&self) -> Result<Vec<serde_json::Value>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT subject FROM audit WHERE action = ?1 ORDER BY seq")?;
        let rows = statement.query_map([CONFIG_RELOADED], |row| row.get::<_, String>(0))?;
        let mut reloads = Vec::new();
        for subject in rows {
            reloads.push(serde_json::from_str(&subject?).unwrap_or_default());
        }
        Ok(reloads)
    }
}
