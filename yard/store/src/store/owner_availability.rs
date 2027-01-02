//! The owner's explicitly changed availability, separate from operating settings.

use super::{Store, StoreError};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;

/// Availability and the time of its last actual change, in Unix milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct OwnerAvailability {
    pub available: bool,
    pub changed_at: Option<i64>,
}

impl Store {
    /// The owner is available until the first change.
    pub fn owner_availability(&self) -> Result<OwnerAvailability, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT available, changed_at FROM owner_availability WHERE id = 1",
                [],
                |row| {
                    Ok(OwnerAvailability {
                        available: row.get(0)?,
                        changed_at: row.get(1)?,
                    })
                },
            )
            .optional()?
            .unwrap_or(OwnerAvailability {
                available: true,
                changed_at: None,
            }))
    }

    /// Record an owner's post or answer in its enclosing transaction.
    pub(in crate::store) fn owner_heard(&self, at: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO owner_availability (id, available, changed_at, last_heard_at)
             VALUES (1, 1, NULL, ?1)
             ON CONFLICT(id) DO UPDATE SET
               changed_at = CASE WHEN available = 0 THEN ?1 ELSE changed_at END,
               available = 1, last_heard_at = ?1",
            [at],
        )?;
        Ok(())
    }

    /// The last time the owner posted or answered after this feature was installed.
    pub fn owner_last_heard(&self) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT last_heard_at FROM owner_availability WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Change the state only when different; a repeated write is not a flip.
    pub fn set_owner_availability(&self, available: bool) -> Result<OwnerAvailability, StoreError> {
        self.conn.execute(
            "INSERT INTO owner_availability (id, available, changed_at)
             VALUES (1, ?1, CASE WHEN ?1 THEN NULL ELSE ?2 END)
             ON CONFLICT(id) DO UPDATE SET available = excluded.available, changed_at = ?2
             WHERE owner_availability.available != excluded.available",
            params![available, self.now().0],
        )?;
        self.owner_availability()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use crate::store::testing::TempDir;
    use crate::values::clock::fake::FakeClock;
    use crate::values::ids::Timestamp;

    #[test]
    fn owner_messages_flip_away_but_other_activity_does_not() {
        use crate::store::posts::{NewPost, PostKind};
        let (store, clock) = crate::store::testing::store();
        let post = |sender: &str, kind, reply_to: Option<i64>| NewPost {
            sender: sender.into(),
            addressee: reply_to.is_none().then(|| "owner".into()),
            kind,
            ticket: None,
            reply_to,
            body: "Hello".into(),
        };
        let question = store
            .new_post(&post("flywheel", PostKind::Question, None))
            .unwrap();
        store.set_owner_availability(false).unwrap();
        let away = store.owner_availability().unwrap();
        clock.advance(Duration::from_secs(1));
        store.react(question.id, "owner", "👍").unwrap();
        store
            .new_post(&post("flywheel", PostKind::Post, Some(question.id)))
            .unwrap();
        store
            .record_owner_said(&crate::store::OwnerSaid {
                ticket: None,
                topic: Some(question.id),
                text: "Yes",
                recorded_by: "surveyor",
                said_at: store.now(),
            })
            .unwrap();
        assert_eq!(store.owner_availability().unwrap(), away);
        assert_eq!(store.owner_last_heard().unwrap(), None);
        clock.advance(Duration::from_secs(1));
        let answer = store
            .new_post(&post("owner", PostKind::Answer, Some(question.id)))
            .unwrap();
        assert_eq!(
            store.owner_availability().unwrap(),
            OwnerAvailability {
                available: true,
                changed_at: Some(answer.at.0)
            }
        );
        assert_eq!(store.owner_last_heard().unwrap(), Some(answer.at.0));
        clock.advance(Duration::from_secs(1));
        let reply = store
            .new_post(&post("owner", PostKind::Post, Some(question.id)))
            .unwrap();
        assert_eq!(
            store.owner_availability().unwrap().changed_at,
            Some(answer.at.0)
        );
        assert_eq!(store.owner_last_heard().unwrap(), Some(reply.at.0));
        store.set_owner_availability(false).unwrap();
        clock.advance(Duration::from_secs(1));
        let reply = store
            .new_post(&post("owner", PostKind::Post, Some(question.id)))
            .unwrap();
        assert_eq!(
            store.owner_availability().unwrap().changed_at,
            Some(reply.at.0)
        );
        assert!(store.owner_availability().unwrap().available);
    }

    #[test]
    fn changes_survive_reopen_and_repeated_writes_do_not_change_time() {
        let dir = TempDir::new("owner-availability", "reopen");
        let path = dir.join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&path, clock.clone()).unwrap();
        assert_eq!(
            store.owner_availability().unwrap(),
            OwnerAvailability {
                available: true,
                changed_at: None
            }
        );
        assert_eq!(store.set_owner_availability(true).unwrap().changed_at, None);
        assert_eq!(
            store.set_owner_availability(false).unwrap(),
            OwnerAvailability {
                available: false,
                changed_at: Some(1_000)
            }
        );
        clock.advance(Duration::from_secs(1));
        assert_eq!(
            store.set_owner_availability(false).unwrap().changed_at,
            Some(1_000)
        );
        drop(store);
        let store = Store::open(&path, clock).unwrap();
        assert_eq!(
            store.owner_availability().unwrap(),
            OwnerAvailability {
                available: false,
                changed_at: Some(1_000)
            }
        );
        assert_eq!(
            store.set_owner_availability(true).unwrap(),
            OwnerAvailability {
                available: true,
                changed_at: Some(2_000)
            }
        );
    }
}
