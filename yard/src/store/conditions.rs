//! Wait conditions `yardd` alerts the owner to: a CI outage and a CI job
//! queued too long. One record per condition; the alert and the note that
//! clears it are `yardd`'s posts to `owner`.

use rusqlite::{OptionalExtension, params};

use super::posts::{NewPost, PostKind};
use super::{Store, StoreError};
use crate::types::{TicketId, Timestamp};

impl Store {
    /// Record that `ticket` waits on condition `key`, opening the condition
    /// if it is not open. Returns when it opened.
    pub fn condition_hold(&self, key: &str, ticket: TicketId) -> Result<Timestamp, StoreError> {
        let tx = self.join()?;
        self.conn.execute(
            "INSERT OR IGNORE INTO conditions (key, opened_at) VALUES (?1, ?2)",
            params![key, self.now().0],
        )?;
        self.conn.execute(
            "INSERT OR IGNORE INTO condition_holders (key, ticket) VALUES (?1, ?2)",
            params![key, ticket.0],
        )?;
        let opened = self.conn.query_row(
            "SELECT opened_at FROM conditions WHERE key = ?1",
            [key],
            |row| row.get(0),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Timestamp(opened))
    }

    /// Write `body` as `yardd`'s alert to `owner` for the open condition
    /// `key`, once: the check and the write are one transaction, so two
    /// passes cannot both write it. Returns whether it wrote.
    pub fn condition_alert(&self, key: &str, body: &str) -> Result<bool, StoreError> {
        let tx = self.join()?;
        let open: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT alert FROM conditions WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        if open != Some(None) {
            return Ok(false);
        }
        let post = self.new_post(&owner_post(PostKind::Alert, None, None, body))?;
        self.conn.execute(
            "UPDATE conditions SET alert = ?2 WHERE key = ?1",
            params![key, post.id],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(true)
    }

    /// `ticket` no longer waits on `key`. The last holder to release closes
    /// the condition; one closed after its alert writes `note` from `yardd`
    /// to `owner`, replying to the alert. Returns whether it closed.
    pub fn condition_release(
        &self,
        key: &str,
        ticket: TicketId,
        note: impl FnOnce(Timestamp) -> String,
    ) -> Result<bool, StoreError> {
        let tx = self.join()?;
        self.conn.execute(
            "DELETE FROM condition_holders WHERE key = ?1 AND ticket = ?2",
            params![key, ticket.0],
        )?;
        let left: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM condition_holders WHERE key = ?1",
            [key],
            |row| row.get(0),
        )?;
        let row: Option<(i64, Option<i64>)> = self
            .conn
            .query_row(
                "SELECT opened_at, alert FROM conditions WHERE key = ?1",
                [key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((opened, alert)) = row.filter(|_| left == 0) else {
            // Other holders remain: this holder's removal still commits.
            if let Some(tx) = tx {
                tx.commit()?;
            }
            return Ok(false);
        };
        self.conn
            .execute("DELETE FROM conditions WHERE key = ?1", [key])?;
        if let Some(alert) = alert {
            let body = note(Timestamp(opened));
            self.new_post(&owner_post(PostKind::Note, None, Some(alert), &body))?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(true)
    }
}

fn owner_post(
    kind: PostKind,
    ticket: Option<TicketId>,
    reply_to: Option<i64>,
    body: &str,
) -> NewPost {
    NewPost {
        sender: "yardd".to_string(),
        addressee: Some("owner".to_string()),
        kind,
        ticket,
        reply_to,
        body: body.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::posts::PostFilter;
    use crate::store::testing::{store, ticket};

    fn owner_posts(store: &Store) -> Vec<super::super::posts::Post> {
        store
            .read_posts(&PostFilter {
                addressee: "owner",
                after: 0,
                kind: None,
                open_questions: false,
            })
            .unwrap()
    }

    #[test]
    fn a_condition_with_two_holders_closes_when_both_have_released() {
        let (store, _) = store();
        let a = ticket(&store, "a", &[]).id;
        let b = ticket(&store, "b", &[]).id;
        store.condition_hold("ci:r", a).unwrap();
        store.condition_hold("ci:r", b).unwrap();
        assert!(store.condition_alert("ci:r", "down").unwrap());

        // The first release keeps the condition open and is kept.
        assert!(!store.condition_release("ci:r", a, |_| "up".into()).unwrap());
        assert_eq!(owner_posts(&store).len(), 1);
        // The second finds one holder, not two, and closes with the note.
        assert!(store.condition_release("ci:r", b, |_| "up".into()).unwrap());
        let posts = owner_posts(&store);
        assert_eq!(posts.len(), 2);
        assert_eq!(posts[1].body, "up");
        // A later occurrence is a new condition and alerts again.
        store.condition_hold("ci:r", a).unwrap();
        assert!(store.condition_alert("ci:r", "down again").unwrap());
    }
}
