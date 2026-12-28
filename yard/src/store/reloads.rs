//! `config.reloaded`: the record of each `yard config reload`
//! (`docs/design/settings.md`, "`yard config reload`"), and `role.added` and
//! `role.removed`, of `yard role add` and `remove`. It has no ticket, so
//! it is a row of the append-only `audit` record, whose `subject` is the
//! JSON object {`by`, `changed`, `roles`}: the key names that differ, never
//! their values, and the names of the roles the config now in force holds.
//!
//! Holds: The config in force (`Live`), which every component of `yardd` reads
//! at each use; `yard config reload` and its `config.reloaded` record
//! (`docs/design/settings.md`).
//!
//! Edit it for: What a reload checks, refuses or records.

use rusqlite::{OptionalExtension, params};
use serde_json::json;

use super::{Store, StoreError};

/// The `audit` action of a reload.
pub(crate) const CONFIG_RELOADED: &str = "config.reloaded";

/// The `audit` action of `yard role add` (`docs/design/roles.md`,
/// Amendment 2026-12-09): {`name`, `by`}.
pub(crate) const ROLE_ADDED: &str = "role.added";

/// The `audit` action of `yard role remove`: {`name`, `by`,
/// `tokens_revoked`, `topics_closed`}.
pub(crate) const ROLE_REMOVED: &str = "role.removed";

impl Store {
    /// Append `config.reloaded` for a reload `by` ran that changed the keys
    /// `changed` and left `roles` as the configured roles.
    pub(crate) fn record_config_reloaded(
        &self,
        by: &str,
        changed: &[String],
        roles: &[&str],
    ) -> Result<(), StoreError> {
        self.record(
            by,
            CONFIG_RELOADED,
            &json!({ "by": by, "changed": changed, "roles": roles }),
        )
    }

    /// Every `config.reloaded`, oldest first, as its payload.
    #[cfg(test)]
    pub(crate) fn config_reloads(&self) -> Result<Vec<serde_json::Value>, StoreError> {
        self.audit_payloads(CONFIG_RELOADED)
    }

    /// Append `role.added` for `name`, added by `by`.
    pub(crate) fn record_role_added(&self, name: &str, by: &str) -> Result<(), StoreError> {
        self.record(by, ROLE_ADDED, &json!({ "name": name, "by": by }))
    }

    /// Append `role.removed` for `name`, removed by `by`, with the ids of
    /// the tokens it revoked and the roots of the topics it closed.
    pub(crate) fn record_role_removed(
        &self,
        name: &str,
        by: &str,
        tokens_revoked: &[i64],
        topics_closed: &[i64],
    ) -> Result<(), StoreError> {
        let subject = json!({
            "name": name,
            "by": by,
            "tokens_revoked": tokens_revoked,
            "topics_closed": topics_closed,
        });
        self.record(by, ROLE_REMOVED, &subject)
    }

    /// Every `role.added` and `role.removed`, oldest first, each as its
    /// action and payload.
    pub(crate) fn role_changes(&self) -> Result<Vec<(String, serde_json::Value)>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT action, subject FROM audit WHERE action IN (?1, ?2) ORDER BY seq")?;
        let rows = statement.query_map([ROLE_ADDED, ROLE_REMOVED], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut changes = Vec::new();
        for row in rows {
            let (action, subject) = row?;
            changes.push((action, serde_json::from_str(&subject).unwrap_or_default()));
        }
        Ok(changes)
    }

    /// Whether `name`'s latest role change is `role.removed`: it was a role
    /// and `yard role remove` took it away.
    pub(crate) fn role_was_removed(&self, name: &str) -> Result<bool, StoreError> {
        let last = self
            .role_changes()?
            .into_iter()
            .rev()
            .find(|(_, subject)| subject["name"] == name);
        Ok(last.is_some_and(|(action, _)| action == ROLE_REMOVED))
    }

    /// Why a write that names `role` as a park's taker or a commitment's
    /// owner is refused: the config in force no longer holds it. A writer
    /// calls it inside the write's transaction. The config in force is what
    /// the latest of `config.reloaded` (the roles it left) and `role.removed`
    /// (appended in the transaction that last checks the removed role's work,
    /// after the reload) says, so a write that checked the config from before
    /// cannot land after that and name the role, whether the role was taken
    /// away by `yard role remove` or by editing `roles.d` and reloading, and
    /// a role put back by either is a role again. With neither on record, or
    /// a `config.reloaded` from before it named the roles, the role is taken
    /// to be configured.
    pub(super) fn removed_role(&self, role: &str) -> Result<Option<String>, StoreError> {
        // The owner is no role: no config lists it.
        if role == super::OWNER {
            return Ok(None);
        }
        let mut statement = self.conn.prepare(
            "SELECT action, subject FROM audit WHERE action IN (?1, ?2) ORDER BY seq DESC",
        )?;
        let mut rows = statement.query([CONFIG_RELOADED, ROLE_REMOVED])?;
        while let Some(row) = rows.next()? {
            let action: String = row.get(0)?;
            let subject: serde_json::Value =
                serde_json::from_str(&row.get::<_, String>(1)?).unwrap_or_default();
            let gone = match action.as_str() {
                ROLE_REMOVED if subject["name"] == role => true,
                CONFIG_RELOADED => match subject["roles"].as_array() {
                    Some(roles) => !roles.iter().any(|name| name == role),
                    None => continue,
                },
                _ => continue,
            };
            return Ok(gone.then(|| {
                format!("{role} was removed as a role: it is not in the config in force")
            }));
        }
        Ok(None)
    }

    /// The roles of the config the latest reload since `yardd` started left
    /// in force; none when it has not reloaded since.
    pub(super) fn roles_since_reload(&self) -> Result<Vec<String>, StoreError> {
        let started = self.service_start()?.map_or(0, |(at, _)| at);
        let subject: Option<String> = self
            .conn
            .query_row(
                "SELECT subject FROM audit WHERE action = ?1 AND at >= ?2
                 ORDER BY seq DESC LIMIT 1",
                params![CONFIG_RELOADED, started],
                |row| row.get(0),
            )
            .optional()?;
        let subject: serde_json::Value = subject
            .and_then(|subject| serde_json::from_str(&subject).ok())
            .unwrap_or_default();
        Ok(serde_json::from_value(subject["roles"].clone()).unwrap_or_default())
    }

    pub(super) fn record(
        &self,
        by: &str,
        action: &str,
        subject: &serde_json::Value,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![by, action, subject.to_string(), self.now().0],
        )?;
        Ok(())
    }

    pub(super) fn audit_payloads(
        &self,
        action: &str,
    ) -> Result<Vec<serde_json::Value>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT subject FROM audit WHERE action = ?1 ORDER BY seq")?;
        let rows = statement.query_map([action], |row| row.get::<_, String>(0))?;
        let mut payloads = Vec::new();
        for subject in rows {
            payloads.push(serde_json::from_str(&subject?).unwrap_or_default());
        }
        Ok(payloads)
    }
}
