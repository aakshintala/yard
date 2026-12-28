//! Operating settings as `yard set` stores them (`docs/design/settings.md`):
//! one row per key, and the store-wide `setting.changed` and
//! `setting.ignored` events. What a value may be is `crate::settings`'s;
//! the store keeps the rows, the rule that admin's value is admin's, and
//! the events, each written in the transaction that changes the row.
//!
//! Edit it for: How a set value is stored.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::{Value, json};

use super::{Store, StoreError};
use crate::types::Timestamp;

/// The name admin's values are stored under.
pub(crate) const ADMIN: &str = "admin";

/// Whether a value `by` set is held: admin's, or the owner's from the
/// console, which a role cannot change and admin and the owner can.
pub(crate) fn holds(by: &str) -> bool {
    by == ADMIN || by == super::OWNER
}

/// One stored value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SettingRow {
    pub(crate) key: String,
    /// The value as TOML text.
    pub(crate) value: String,
    pub(crate) by: String,
    pub(crate) why: String,
    pub(crate) at: Timestamp,
    /// Why the file no longer allows the value, when start found so; the
    /// file's value is in force instead.
    pub ignored: Option<String>,
}

/// One store-wide settings event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SettingEvent {
    pub(crate) seq: i64,
    pub name: String,
    pub payload: Value,
    pub(crate) at: Timestamp,
}

impl Store {
    /// Every stored value, by key.
    pub fn settings(&self) -> Result<Vec<SettingRow>, StoreError> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT key, value, by, why, at, ignored FROM settings ORDER BY key")?;
        let rows = statement
            .query_map([], |row| {
                Ok(SettingRow {
                    key: row.get(0)?,
                    value: row.get(1)?,
                    by: row.get(2)?,
                    why: row.get(3)?,
                    at: Timestamp(row.get(4)?),
                    ignored: row.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Set `key` to `value`, or back to the file's with `None`, as `by`,
    /// and append `setting.changed` {`key`, `from`, `to`, `by`, `why`, `decision`}: `from`
    /// is the value stored before and `to` the new one, each null for the
    /// file's. A value admin or the owner set ([`holds`]) is changed only by
    /// admin or the owner. `check` is given
    /// the rows as they would be after the change and refuses with the
    /// reason; inside the transaction, so nothing is written when it does.
    #[cfg(test)]
    pub(crate) fn set_setting(
        &self,
        key: &str,
        value: Option<&str>,
        by: &str,
        why: &str,
        check: impl FnOnce(&[SettingRow]) -> Result<(), String>,
    ) -> Result<SettingEvent, StoreError> {
        self.set_setting_with_chief(key, value, by, why, None, check)
    }

    /// As `set_setting`, also protecting values set by the configured chief.
    #[cfg(test)]
    pub(crate) fn set_setting_with_chief(
        &self,
        key: &str,
        value: Option<&str>,
        by: &str,
        why: &str,
        chief: Option<&str>,
        check: impl FnOnce(&[SettingRow]) -> Result<(), String>,
    ) -> Result<SettingEvent, StoreError> {
        self.set_setting_approved(key, value, (by, why, None), chief, check)
    }

    /// As `set_setting_with_chief`, recording the decision beside the value.
    pub(crate) fn set_setting_approved(
        &self,
        key: &str,
        value: Option<&str>,
        attribution: (&str, &str, Option<i64>),
        chief: Option<&str>,
        check: impl FnOnce(&[SettingRow]) -> Result<(), String>,
    ) -> Result<SettingEvent, StoreError> {
        let (by, why, decision) = attribution;
        self.joined(|| {
            let (from, now) = self.try_setting(key, value, by, chief, check)?;
            match value {
                Some(value) => self.conn.execute(
                    "INSERT INTO settings (key, value, by, why, at, ignored)
                     VALUES (?1, ?2, ?3, ?4, ?5, NULL)
                     ON CONFLICT (key) DO UPDATE
                     SET value = ?2, by = ?3, why = ?4, at = ?5, ignored = NULL",
                    params![key, value, by, why, now.0],
                )?,
                None => self
                    .conn
                    .execute("DELETE FROM settings WHERE key = ?1", [key])?,
            };
            // The event `setting.changed` {`key`, `from`, `to`, `by`, `why`, `decision`}: `yard set` stored
            // `to` for `key` (`docs/design/settings.md`), `from` being the value set before;
            // each is the value's TOML text, null for the file's (`to` is null on `--clear`).
            // `decision` is the approving post id, null when none was needed.
            // Store-wide, in `setting_events` with no ticket, in the transaction that writes
            // the row.
            self.append_setting_event(
                "setting.changed",
                &json!({
                    "key": key,
                    "from": from.map(|row| row.value),
                    "to": value,
                    "by": by,
                    "why": why,
                    "decision": decision,
                }),
            )
        })
    }

    /// The checks of [`Store::set_setting_with_chief`], writing nothing:
    /// the lock, then `check` on the rows as they would be. Gives the row
    /// as it is now and the time the change would be at.
    pub(crate) fn try_setting(
        &self,
        key: &str,
        value: Option<&str>,
        by: &str,
        chief: Option<&str>,
        check: impl FnOnce(&[SettingRow]) -> Result<(), String>,
    ) -> Result<(Option<SettingRow>, Timestamp), StoreError> {
        let mut rows = self.settings()?;
        let before = rows.iter().position(|row| row.key == key);
        let from = before.map(|at| rows[at].clone());
        // A value admin or the owner set locks its key, the tier keys
        // under it and the key above it: `models.build` and
        // `models.build.normal` overlap, so neither is a way round the
        // other. The owner sets a value as one admin set
        // (console-api.md, Amendment 13): either may change the other's.
        let overlaps = |other: &str| {
            other == key
                || other
                    .strip_prefix(key)
                    .is_some_and(|rest| rest.starts_with('.'))
                || key
                    .strip_prefix(other)
                    .is_some_and(|rest| rest.starts_with('.'))
        };
        if !holds(by)
            && let Some(locked) = rows.iter().find(|row| {
                (holds(&row.by) || (chief == Some(row.by.as_str()) && chief != Some(by)))
                    && overlaps(&row.key)
            })
        {
            let when = super::cards::when_words(locked.at, self.now());
            return Err(StoreError::SettingRefused(match locked.key == key {
                true => format!(
                    "{key} was set by {} at {when}: only the owner or admin changes it; \
                     ask the owner",
                    locked.by
                ),
                false => format!(
                    "{key} overlaps {}, which was set by {} at {when}: only the owner or \
                     admin changes it; ask the owner",
                    locked.key, locked.by
                ),
            }));
        }
        let now = self.now();
        if let Some(at) = before {
            rows.remove(at);
        }
        if let Some(value) = value {
            rows.push(SettingRow {
                key: key.to_string(),
                value: value.to_string(),
                by: by.to_string(),
                why: String::new(),
                at: now,
                ignored: None,
            });
        }
        check(&rows).map_err(StoreError::SettingRefused)?;
        Ok((from, now))
    }

    /// Mark `key`'s value as not used, for `reason`, and append
    /// `setting.ignored` {`key`, `value`, `reason`} once: a value already
    /// marked for the same reason is left alone. Returns whether it was
    /// newly marked.
    pub(crate) fn ignore_setting(&self, key: &str, reason: &str) -> Result<bool, StoreError> {
        self.joined(|| {
            let row: Option<(String, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT value, ignored FROM settings WHERE key = ?1",
                    [key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((value, ignored)) = row else {
                return Ok(false);
            };
            if ignored.as_deref() == Some(reason) {
                return Ok(false);
            }
            self.conn.execute(
                "UPDATE settings SET ignored = ?2 WHERE key = ?1",
                params![key, reason],
            )?;
            // The event `setting.ignored` {`key`, `value`, `reason`}: at start, a stored value
            // the file no longer allows (its bound, its pool, or the load check with the other
            // values of its table) is not used, and the file's is in force. Appended once per
            // value and reason, in `setting_events`.
            self.append_setting_event(
                "setting.ignored",
                &json!({"key": key, "value": value, "reason": reason}),
            )?;
            Ok(true)
        })
    }

    /// Use `key`'s value again: the file allows it once more.
    pub(crate) fn use_setting(&self, key: &str) -> Result<(), StoreError> {
        self.conn
            .execute("UPDATE settings SET ignored = NULL WHERE key = ?1", [key])?;
        Ok(())
    }

    /// The routing this store was opened with.
    #[cfg(test)]
    pub(crate) fn routing(&self) -> &super::ParkRouting {
        &self.routing
    }

    /// Every settings event, oldest first.
    pub fn setting_events(&self) -> Result<Vec<SettingEvent>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT seq, name, payload, at FROM setting_events ORDER BY seq")?;
        let rows = statement
            .query_map([], |row| {
                let payload: String = row.get(2)?;
                Ok(SettingEvent {
                    seq: row.get(0)?,
                    name: row.get(1)?,
                    payload: serde_json::from_str(&payload).unwrap_or(Value::Null),
                    at: Timestamp(row.get(3)?),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    fn append_setting_event(
        &self,
        name: &str,
        payload: &Value,
    ) -> Result<SettingEvent, StoreError> {
        let at = self.now();
        let seq = self.conn.query_row(
            "INSERT INTO setting_events (name, payload, at) VALUES (?1, ?2, ?3) RETURNING seq",
            params![name, payload.to_string(), at.0],
            |row| row.get(0),
        )?;
        Ok(SettingEvent {
            seq,
            name: name.to_string(),
            payload: payload.clone(),
            at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    #[test]
    fn a_set_is_stored_with_its_event_and_a_clear_removes_it() {
        let (store, _) = store();
        let set = store
            .set_setting(
                "waits.ci_minutes",
                Some("90"),
                "flywheel",
                "slow CI",
                |_| Ok(()),
            )
            .unwrap();
        assert_eq!(set.name, "setting.changed");
        assert_eq!(
            set.payload,
            json!({"key": "waits.ci_minutes", "from": null, "to": "90", "by": "flywheel",
                   "why": "slow CI", "decision": null})
        );
        let changed = store
            .set_setting(
                "waits.ci_minutes",
                Some("120"),
                "switchyard",
                "slower",
                |_| Ok(()),
            )
            .unwrap();
        assert_eq!(changed.payload["from"], "90");
        assert_eq!(changed.payload["to"], "120");
        assert_eq!(store.settings().unwrap()[0].by, "switchyard");
        let cleared = store
            .set_setting("waits.ci_minutes", None, "flywheel", "back", |_| Ok(()))
            .unwrap();
        assert_eq!(cleared.payload["from"], "120");
        assert_eq!(cleared.payload["to"], Value::Null);
        assert!(store.settings().unwrap().is_empty());
        assert_eq!(store.setting_events().unwrap().len(), 3);
    }

    #[test]
    fn a_refused_check_writes_nothing() {
        let (store, _) = store();
        let refused = store.set_setting("waits.ci_minutes", Some("0"), "flywheel", "w", |rows| {
            assert_eq!(rows.len(), 1);
            Err("no".to_string())
        });
        assert!(matches!(refused, Err(StoreError::SettingRefused(why)) if why == "no"));
        assert!(store.settings().unwrap().is_empty());
        assert!(store.setting_events().unwrap().is_empty());
    }

    #[test]
    fn admins_value_is_changed_by_admin_only() {
        let (store, _) = store();
        store
            .set_setting(
                "waits.ci_minutes",
                Some("90"),
                ADMIN,
                "owner's call",
                |_| Ok(()),
            )
            .unwrap();
        for value in [Some("30"), None] {
            let refused = store.set_setting("waits.ci_minutes", value, "flywheel", "w", |_| Ok(()));
            assert!(
                matches!(&refused, Err(StoreError::SettingRefused(why)) if why.contains("admin")),
                "{refused:?}"
            );
        }
        assert_eq!(store.settings().unwrap()[0].value, "90");
        store
            .set_setting("waits.ci_minutes", None, ADMIN, "done", |_| Ok(()))
            .unwrap();
        assert!(store.settings().unwrap().is_empty());
    }

    #[test]
    fn an_ignored_value_is_marked_once_per_reason() {
        let (store, _) = store();
        store
            .set_setting(
                "models.fix",
                Some("[\"gone\"]"),
                "flywheel",
                "w",
                |_| Ok(()),
            )
            .unwrap();
        assert!(
            store
                .ignore_setting("models.fix", "not in the file")
                .unwrap()
        );
        assert!(
            !store
                .ignore_setting("models.fix", "not in the file")
                .unwrap()
        );
        let events = store.setting_events().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[1].payload,
            json!({"key": "models.fix", "value": "[\"gone\"]", "reason": "not in the file"})
        );
        assert_eq!(
            store.settings().unwrap()[0].ignored.as_deref(),
            Some("not in the file")
        );
        store.use_setting("models.fix").unwrap();
        assert_eq!(store.settings().unwrap()[0].ignored, None);
    }
}
