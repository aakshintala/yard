//! Storage for open-app devices and their waiting notifications. This queue is
//! separate from push delivery: the sender ([`crate::push`]) puts a row here
//! where it would send an Apple device a request.

use rusqlite::{OptionalExtension, params};
use serde_json::json;

use super::push::PUSH_SUBSCRIBED;
use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// A registered open-app device. The token is a credential and must not be logged.
pub struct AppNotificationDevice {
    pub id: i64,
    pub token: String,
    pub label: String,
    pub(crate) added_at: Timestamp,
    /// When the newest row was made for it.
    pub(crate) last_sent_at: Option<Timestamp>,
}

const COLUMNS: &str = "id, token, label, added_at, last_sent_at";

fn device(row: &rusqlite::Row<'_>) -> rusqlite::Result<AppNotificationDevice> {
    Ok(AppNotificationDevice {
        id: row.get(0)?,
        token: row.get(1)?,
        label: row.get(2)?,
        added_at: Timestamp(row.get(3)?),
        last_sent_at: row.get::<_, Option<i64>>(4)?.map(Timestamp),
    })
}

/// The content to keep for one open-app device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAppNotification {
    pub title: String,
    pub subtitle: Option<String>,
    pub body: String,
    pub thread: Option<i64>,
    pub record: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub created_at: i64,
}

/// A waiting notification and its globally increasing paging cursor.
#[derive(Debug, PartialEq, Eq)]
pub struct WaitingAppNotification {
    pub id: i64,
    pub content: NewAppNotification,
}

/// A page and the cursor for the next read; zero denotes an empty queue.
#[derive(Debug, PartialEq, Eq)]
pub struct AppNotificationPage {
    pub last: i64,
    pub rows: Vec<WaitingAppNotification>,
}

impl Store {
    /// Register a lowercase 32-byte hex token, or relabel its existing device.
    pub fn add_app_notification_device(&self, token: &str, label: &str) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "INSERT INTO app_notification_devices (token, label, added_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(token) DO UPDATE SET label = excluded.label RETURNING id",
            params![token, label, self.now().0],
            |row| row.get(0),
        )?)
    }

    /// Associate a registration with the passkey of its latest session, and
    /// record it. The caller holds the same transaction as the registration.
    pub(crate) fn bind_app_notification_device(
        &self,
        id: i64,
        credential: i64,
        by: &str,
    ) -> Result<(), StoreError> {
        let label: String = self.conn.query_row(
            "UPDATE app_notification_devices SET credential = ?2 WHERE id = ?1 RETURNING label",
            params![id, credential],
            |row| row.get(0),
        )?;
        self.audit_push(by, PUSH_SUBSCRIBED, json!({ "device": id, "label": label }))
    }

    /// The devices of a revoked passkey, or of one that is unknown.
    pub(super) fn app_notification_devices_of(
        &self,
        credential: i64,
    ) -> Result<Vec<i64>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id FROM app_notification_devices
             WHERE credential = ?1 OR credential IS NULL ORDER BY id",
        )?;
        let rows = statement.query_map([credential], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Look up an app's registration by its token.
    pub fn app_notification_device(
        &self,
        token: &str,
    ) -> Result<Option<AppNotificationDevice>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM app_notification_devices WHERE token = ?1"),
                [token],
                device,
            )
            .optional()?)
    }

    /// Every registered open-app device, oldest first.
    pub fn app_notification_devices(&self) -> Result<Vec<AppNotificationDevice>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM app_notification_devices ORDER BY id"
        ))?;
        let rows = stmt.query_map([], device)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Remove a device and all its waiting notifications.
    pub fn remove_app_notification_device(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self
            .conn
            .execute("DELETE FROM app_notification_devices WHERE id = ?1", [id])?
            != 0)
    }

    /// Enqueue one notification for an existing device.
    pub fn enqueue_app_notification(
        &self,
        device_id: i64,
        content: &NewAppNotification,
    ) -> Result<i64, StoreError> {
        self.conn.execute(
            "INSERT INTO app_waiting_notifications (device_id, title, subtitle, body, thread, record, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![device_id, content.title, content.subtitle, content.body, content.thread, content.record, content.created_at],
        )?;
        let row = self.conn.last_insert_rowid();
        self.conn.execute(
            "UPDATE app_notification_devices SET last_sent_at = ?2 WHERE id = ?1",
            params![device_id, content.created_at],
        )?;
        Ok(row)
    }

    /// Read at most 50 rows after the exclusive cursor. Without a cursor,
    /// return no rows and the newest number. Reading never deletes rows.
    pub fn waiting_app_notifications(
        &self,
        device_id: i64,
        after: Option<i64>,
    ) -> Result<AppNotificationPage, StoreError> {
        self.reading(|| {
            let mut rows = Vec::new();
        if let Some(after) = after {
            let mut stmt = self.conn.prepare(
                "SELECT id, title, subtitle, body, thread, record, created_at FROM app_waiting_notifications
                 WHERE device_id = ?1 AND id > ?2 ORDER BY id LIMIT 50",
            )?;
            rows = stmt
                .query_map(params![device_id, after], |row| {
                    Ok(WaitingAppNotification {
                        id: row.get(0)?,
                        content: NewAppNotification {
                            title: row.get(1)?,
                            subtitle: row.get(2)?,
                            body: row.get(3)?,
                            thread: row.get(4)?,
                            record: row.get(5)?,
                            created_at: row.get(6)?,
                        },
                    })
                })?
                .collect::<Result<_, _>>()?;
        }
        let last = match rows.last() {
            Some(row) => row.id,
            None => self.conn.query_row(
                "SELECT COALESCE(MAX(id), 0) FROM app_waiting_notifications WHERE device_id = ?1",
                [device_id],
                |row| row.get(0),
            )?,
        };
            Ok(AppNotificationPage { last, rows })
        })
    }

    /// Delete rows older than one hour at `now` (Unix milliseconds).
    pub fn expire_app_notifications(&self, now: i64) -> Result<usize, StoreError> {
        Ok(self.conn.execute(
            "DELETE FROM app_waiting_notifications WHERE created_at < ?1",
            [now.saturating_sub(3_600_000)],
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::values::clock::SystemClock;
    use std::sync::Arc;

    #[test]
    fn a_concurrent_enqueue_does_not_skip_a_notification() {
        use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = crate::store::testing::TempDir::new("app-notifications", "snapshot");
        let path = dir.join("yard.db");
        let mut reader = Store::open(&path, Arc::new(SystemClock)).unwrap();
        let device = reader
            .add_app_notification_device(&"a".repeat(64), "a")
            .unwrap();
        let writer = rusqlite::Connection::open(&path).unwrap();
        let fired = Arc::new(AtomicBool::new(false));
        let seen = fired.clone();
        reader.conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(ctx.action, AuthAction::Function { function_name } if function_name.eq_ignore_ascii_case("max")) && !seen.swap(true, Ordering::SeqCst) {
                writer.execute(
                    "INSERT INTO app_waiting_notifications (device_id, title, body, created_at) VALUES (?1, 'new', 'body', 0)",
                    [device],
                ).unwrap();
            }
            Authorization::Allow
        })).unwrap();

        // The insert commits after the empty page query, before the fallback
        // newest-number query. It must not advance the cursor past that row.
        let page = reader.waiting_app_notifications(device, Some(0)).unwrap();
        assert!(fired.load(Ordering::SeqCst));
        assert_eq!(
            page,
            AppNotificationPage {
                last: 0,
                rows: vec![]
            }
        );
        let next = reader
            .waiting_app_notifications(device, Some(page.last))
            .unwrap();
        assert_eq!(next.rows.len(), 1);
        assert_eq!(next.rows[0].content.title, "new");
        assert_eq!(next.last, next.rows[0].id);
    }

    #[test]
    fn queue_registration_paging_expiry_and_removal() {
        let store = Store::in_memory(Arc::new(SystemClock)).unwrap();
        let token = "a".repeat(64);
        let a = store.add_app_notification_device(&token, "a").unwrap();
        assert_eq!(
            store
                .add_app_notification_device(&token, "renamed")
                .unwrap(),
            a
        );
        assert_eq!(
            store
                .app_notification_device(&token)
                .unwrap()
                .unwrap()
                .label,
            "renamed"
        );
        assert_eq!(store.app_notification_devices().unwrap().len(), 1);
        assert!(store.add_app_notification_device("AB", "bad").is_err());
        let b = store
            .add_app_notification_device(&"b".repeat(64), "b")
            .unwrap();
        assert_eq!(
            store.waiting_app_notifications(a, None).unwrap(),
            AppNotificationPage {
                last: 0,
                rows: vec![]
            }
        );
        let mut content = NewAppNotification {
            title: "title".into(),
            subtitle: Some("subtitle".into()),
            body: "body".into(),
            thread: Some(42),
            record: Some("record".into()),
            created_at: 0,
        };
        let first = store.enqueue_app_notification(a, &content).unwrap();
        let other = store.enqueue_app_notification(b, &content).unwrap();
        content.created_at = 1;
        let mut newest = 0;
        for _ in 0..51 {
            newest = store.enqueue_app_notification(a, &content).unwrap();
        }
        assert_eq!(
            store.waiting_app_notifications(a, None).unwrap(),
            AppNotificationPage {
                last: newest,
                rows: vec![]
            }
        );
        let page = store.waiting_app_notifications(a, Some(0)).unwrap();
        assert_eq!(page.rows.len(), 50);
        assert_eq!(page.rows[0].id, first);
        let mut original = content.clone();
        original.created_at = 0;
        assert_eq!(page.rows[0].content, original);
        assert_eq!(page.last, page.rows[49].id);
        let next = store.waiting_app_notifications(a, Some(page.last)).unwrap();
        assert_eq!(next.rows.len(), 2);
        assert_eq!(next.last, newest);
        assert_eq!(
            store.waiting_app_notifications(a, Some(newest)).unwrap(),
            AppNotificationPage {
                last: newest,
                rows: vec![]
            }
        );
        assert_eq!(store.expire_app_notifications(3_600_000).unwrap(), 0);
        assert_eq!(store.expire_app_notifications(3_600_001).unwrap(), 2);
        assert!(store.remove_app_notification_device(a).unwrap());
        assert!(!store.remove_app_notification_device(a).unwrap());
        assert!(store.enqueue_app_notification(a, &content).is_err());
        assert_eq!(
            store
                .waiting_app_notifications(a, Some(0))
                .unwrap()
                .rows
                .len(),
            0
        );
        assert!(store.remove_app_notification_device(b).unwrap());
        let c = store
            .add_app_notification_device(&"c".repeat(64), "c")
            .unwrap();
        let later = store.enqueue_app_notification(c, &content).unwrap();
        assert!(later > newest && newest > other);
        assert_eq!(
            store
                .waiting_app_notifications(c, Some(newest))
                .unwrap()
                .rows[0]
                .id,
            later
        );
    }
}
