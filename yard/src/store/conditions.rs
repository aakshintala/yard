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
