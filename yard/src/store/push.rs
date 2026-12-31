//! The devices notifications go to and the owner's switches
//! (docs/design/console-api.md, Amendment 2026-12-05 (9)). The key pair that
//! signs the sends is a file (docs/design/console-api.md), never a row.
//! Also holds the sender's durable progress and per-device delivery obligations.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// A device was subscribed.
pub(crate) const PUSH_SUBSCRIBED: &str = "push.subscribed";
/// A device was removed: by the owner, by a "gone" answer or by a rotate.
pub(crate) const PUSH_REMOVED: &str = "push.removed";
/// A send to a device failed.
pub(crate) const PUSH_FAILED: &str = "push.failed";

/// One subscribed device. `endpoint`, `p256dh` and `auth` are what the
/// browser handed over; the endpoint is never shown in a read. An app
/// device (`kind` [`APNS`]) keeps its token in `endpoint`, empty keys, and
/// the `environment` it registered under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PushDevice {
    pub(crate) id: i64,
    pub(crate) endpoint: String,
    pub(crate) p256dh: String,
    pub(crate) auth: String,
    pub(crate) label: String,
    /// The key pair and console origin it was made under.
    pub(crate) bound_to: String,
    pub(crate) added_at: Timestamp,
    pub(crate) last_sent_at: Option<Timestamp>,
    pub(crate) failing_since: Option<Timestamp>,
    /// `web` for a browser's Web Push subscription, or [`APNS`].
    pub(crate) kind: String,
    /// `sandbox` or `production` for an app device; `None` for a browser.
    pub(crate) environment: Option<String>,
    /// An app device's P-256 public key, raw X9.63 in base64, to which a
    /// notification's title and card id are encrypted (app.md, Encrypted
    /// notifications); `None` for a browser and an app that sent none.
    pub(crate) device_key: Option<String>,
}

/// The Yard app, through Apple's push service.
pub(crate) const APNS: &str = "apns";

impl PushDevice {
    /// Whether this is the Yard app, sent to through Apple's push service.
    pub(crate) fn is_app(&self) -> bool {
        self.kind == APNS
    }
}

/// The three switches, under More, "Notifications".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PushSwitches {
    pub(crate) needs_you: bool,
    pub(crate) alerts: bool,
    pub(crate) replies: bool,
}

impl Default for PushSwitches {
    fn default() -> Self {
        PushSwitches {
            needs_you: true,
            alerts: true,
            replies: false,
        }
    }
}

const COLUMNS: &str = "id, endpoint, p256dh, auth, label, bound_to, added_at, last_sent_at, \
                       failing_since, kind, environment, device_key";

fn device(row: &rusqlite::Row<'_>) -> rusqlite::Result<PushDevice> {
    Ok(PushDevice {
        id: row.get(0)?,
        endpoint: row.get(1)?,
        p256dh: row.get(2)?,
        auth: row.get(3)?,
        label: row.get(4)?,
        bound_to: row.get(5)?,
        added_at: Timestamp(row.get(6)?),
        last_sent_at: row.get::<_, Option<i64>>(7)?.map(Timestamp),
        failing_since: row.get::<_, Option<i64>>(8)?.map(Timestamp),
        kind: row.get(9)?,
        environment: row.get(10)?,
        device_key: row.get(11)?,
    })
}

impl Store {
    /// The last committed notification cursor and outstanding deliveries.
    pub(crate) fn push_delivery(&self) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT state FROM push_delivery WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// Commit progress and all device obligations together, before sending.
    pub(crate) fn save_push_delivery(&self, state: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO push_delivery (id, state) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET state = excluded.state",
            [state],
        )?;
        Ok(())
    }

    /// Store a device made under `bound_to`, or relabel and rekey the one
    /// with this endpoint. Returns its id.
    #[cfg(test)]
    pub(crate) fn add_push_device(
        &self,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        label: &str,
        bound_to: &str,
        by: &str,
    ) -> Result<i64, StoreError> {
        let id: i64 = self.conn.query_row(
            "INSERT INTO push_subscriptions (endpoint, p256dh, auth, label, bound_to, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (endpoint) DO UPDATE SET
                 p256dh = excluded.p256dh, auth = excluded.auth, label = excluded.label,
                 bound_to = excluded.bound_to, failing_since = NULL
             RETURNING id",
            params![endpoint, p256dh, auth, label, bound_to, self.now().0],
            |row| row.get(0),
        )?;
        self.audit_push(by, PUSH_SUBSCRIBED, json!({ "device": id, "label": label }))?;
        Ok(id)
    }

    /// Store the Yard app on a device, by its push `token` and the
    /// `environment` it registered under, with its `key` when it sent one,
    /// or relabel the one with this token: its key is replaced, and cleared
    /// when none is sent. Returns its id. The token and key are in no event.
    pub(crate) fn add_apns_device(
        &self,
        token: &str,
        environment: &str,
        key: Option<&str>,
        label: &str,
        bound_to: &str,
        by: &str,
    ) -> Result<i64, StoreError> {
        let id: i64 = self.conn.query_row(
            "INSERT INTO push_subscriptions
                 (endpoint, p256dh, auth, label, bound_to, added_at, kind, environment,
                  device_key)
             VALUES (?1, '', '', ?2, ?3, ?4, 'apns', ?5, ?6)
             ON CONFLICT (endpoint) DO UPDATE SET
                 label = excluded.label, bound_to = excluded.bound_to,
                 environment = excluded.environment, device_key = excluded.device_key,
                 failing_since = NULL
             RETURNING id",
            params![token, label, bound_to, self.now().0, environment, key],
            |row| row.get(0),
        )?;
        self.audit_push(by, PUSH_SUBSCRIBED, json!({ "device": id, "label": label }))?;
        Ok(id)
    }

    /// Associate a registration with the passkey of its latest session.
    /// The caller holds the same transaction as the subscription write.
    pub fn bind_push_device(&self, id: i64, credential: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE push_subscriptions SET credential = ?2 WHERE id = ?1",
            params![id, credential],
        )?;
        Ok(())
    }

    /// End registrations of a revoked passkey and legacy registrations whose
    /// passkey is unknown, recording the normal removal event for each.
    pub(super) fn remove_push_devices_for_credential(
        &self,
        credential: i64,
        by: &str,
    ) -> Result<(), StoreError> {
        let ids = {
            let mut statement = self.conn.prepare(
                "SELECT id FROM push_subscriptions WHERE credential = ?1 OR credential IS NULL ORDER BY id",
            )?;
            let rows = statement.query_map([credential], |row| row.get::<_, i64>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let apps = self.app_notification_devices_of(credential)?;
        for id in ids.into_iter().chain(apps) {
            self.remove_push_device(id, by, "passkey revoked")?;
        }
        Ok(())
    }

    /// Remove device `id`, an open app's too; false when no device has it.
    pub(crate) fn remove_push_device(
        &self,
        id: i64,
        by: &str,
        why: &str,
    ) -> Result<bool, StoreError> {
        let removed = self
            .conn
            .execute("DELETE FROM push_subscriptions WHERE id = ?1", [id])?
            > 0
            || self.remove_app_notification_device(id)?;
        if removed {
            self.audit_push(by, PUSH_REMOVED, json!({ "device": id, "why": why }))?;
        }
        Ok(removed)
    }

    /// Remove every device not made under `bound_to`, in one transaction:
    /// each was made with a key pair or for a console origin that is no
    /// longer the current one. Returns how many.
    pub(crate) fn remove_push_devices_not_bound_to(
        &self,
        bound_to: &str,
        by: &str,
        why: &str,
    ) -> Result<usize, StoreError> {
        let tx = self.join()?;
        let mut removed = 0;
        for device in self.push_devices()? {
            if device.bound_to != bound_to {
                removed += usize::from(self.remove_push_device(device.id, by, why)?);
            }
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(removed)
    }

    /// Every device, oldest first.
    pub(crate) fn push_devices(&self) -> Result<Vec<PushDevice>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM push_subscriptions ORDER BY id"
        ))?;
        let rows = statement.query_map([], device)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Device `id`, if it is still subscribed.
    pub(crate) fn push_device(&self, id: i64) -> Result<Option<PushDevice>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM push_subscriptions WHERE id = ?1"),
                [id],
                device,
            )
            .optional()?)
    }

    /// A send to device `id` reached its push service.
    pub(crate) fn push_sent(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE push_subscriptions SET last_sent_at = ?2, failing_since = NULL WHERE id = ?1",
            params![id, self.now().0],
        )?;
        Ok(())
    }

    /// A send to device `id` failed with `status`, or with no answer.
    pub(crate) fn push_failed(&self, id: i64, status: Option<u16>) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE push_subscriptions SET failing_since = COALESCE(failing_since, ?2)
             WHERE id = ?1",
            params![id, self.now().0],
        )?;
        self.audit_push(
            crate::store::YARDD,
            PUSH_FAILED,
            json!({ "device": id, "status": status }),
        )
    }

    /// The owner's three switches.
    pub(crate) fn push_switches(&self) -> Result<PushSwitches, StoreError> {
        Ok(self.conn.query_row(
            "SELECT needs_you, alerts, replies FROM push_settings WHERE id = 1",
            [],
            |row| {
                Ok(PushSwitches {
                    needs_you: row.get(0)?,
                    alerts: row.get(1)?,
                    replies: row.get(2)?,
                })
            },
        )?)
    }

    /// Set the three switches.
    pub(crate) fn set_push_switches(&self, switches: PushSwitches) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE push_settings SET needs_you = ?1, alerts = ?2, replies = ?3 WHERE id = 1",
            params![switches.needs_you, switches.alerts, switches.replies],
        )?;
        Ok(())
    }

    pub(super) fn audit_push(
        &self,
        by: &str,
        action: &str,
        subject: serde_json::Value,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![by, action, subject.to_string(), self.now().0],
        )?;
        Ok(())
    }
}
