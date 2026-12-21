//! Durable, frozen alert sweep membership and reply-only delivery state.
//! Prepared for the sweep dispatcher; none of these methods route activations.

use rusqlite::params;

use crate::store::{Store, StoreError};

#[cfg(test)]
mod tests;

impl Store {
    /// Register a yardd alert for a role, preserving any explicit reply that
    /// predates registration. Returns false for a post that is not such an alert.
    /// Immediate second-review alerts must not be registered by the dispatcher.
    pub fn track_alert_delivery(&self, post: i64, role: &str) -> Result<bool, StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO alert_delivery (post, role, answered_by)
             SELECT p.id, p.addressee,
               (SELECT MIN(r.id) FROM posts r WHERE r.reply_to = p.id
                AND r.sender = p.addressee AND r.kind <> 'event')
             FROM posts p WHERE p.id = ?1 AND p.sender = 'yardd'
               AND p.kind = 'alert' AND p.addressee = ?2",
            params![post, role],
        )?;
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM alert_delivery WHERE post = ?1 AND role = ?2)",
            params![post, role],
            |row| row.get(0),
        )?)
    }

    /// Freeze the caller's rechecked candidate list at a clock boundary.
    /// Repeating a sweep returns its original batch, never appending members.
    /// The caller omits cleared/answered alerts and queues nothing for an empty list.
    /// A member of an unfinished batch cannot also enter a later batch.
    pub fn create_alert_batch(
        &self,
        role: &str,
        sweep_at: i64,
        posts: &[i64],
    ) -> Result<i64, StoreError> {
        self.joined(|| {
            let inserted = self.conn.execute(
                "INSERT OR IGNORE INTO alert_batches (role, sweep_at) VALUES (?1, ?2)",
                params![role, sweep_at],
            )?;
            let batch = self.conn.query_row(
                "SELECT id FROM alert_batches WHERE role = ?1 AND sweep_at = ?2",
                params![role, sweep_at],
                |row| row.get(0),
            )?;
            if inserted != 0 {
                for post in posts {
                    self.conn.execute(
                        "INSERT OR IGNORE INTO alert_batch_members (batch, post)
                         SELECT ?1, d.post FROM alert_delivery d
                         WHERE d.post = ?2 AND d.role = ?3 AND d.answered_by IS NULL
                         AND NOT EXISTS (SELECT 1 FROM alert_batch_members m
                           JOIN alert_batches b ON b.id = m.batch
                           WHERE m.post = d.post AND b.ended_at IS NULL)",
                        params![batch, post, role],
                    )?;
                }
            }
            Ok(batch)
        })
    }

    /// Original membership, including members omitted by the launch recheck.
    pub fn alert_batch_members(&self, batch: i64) -> Result<Vec<i64>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT post FROM alert_batch_members WHERE batch = ?1 ORDER BY post")?;
        Ok(stmt
            .query_map([batch], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Reply-only delivery state; resolution is independent and is not changed.
    pub fn alert_delivery_answered(&self, post: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM alert_delivery WHERE post = ?1
             AND answered_by IS NOT NULL)",
            [post],
            |row| row.get(0),
        )?)
    }

    /// End for any outcome, including restart recovery. Unanswered members can
    /// enter a later sweep; historical membership is never removed or rebuilt.
    pub fn end_alert_batch(&self, batch: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE alert_batches SET ended_at = COALESCE(ended_at, ?2) WHERE id = ?1",
            params![batch, self.now().0],
        )?;
        Ok(())
    }
}
