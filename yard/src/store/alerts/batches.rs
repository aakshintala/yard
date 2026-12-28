//! Drives clock-aligned alert sweeps, frozen membership and reply-only delivery.

use rusqlite::{OptionalExtension, params};

use crate::store::{Post, Store, StoreError, Subject, SubjectKind, TicketState};

#[cfg(test)]
mod tests;

impl Store {
    /// Take an alert out of the sweep (a second-review card, a red release
    /// run, a failed listed workflow) and start its role's activation now,
    /// in the writer's transaction. No pending alerts are pulled forward.
    pub(crate) fn immediate_alert(&self, post: &Post) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE alert_delivery SET batched = 0 WHERE post = ?1",
            [post.id],
        )?;
        if !self.routing.activating.contains_key(&post.addressee)
            || self.routing.unbudgeted.contains(&post.addressee)
        {
            return Ok(());
        }
        self.queue_activation(
            &post.addressee,
            Subject::of(SubjectKind::Post, Some(post.id)),
            post.ticket,
            false,
            "yardd",
        )?;
        Ok(())
    }

    /// Run the latest fixed clock boundary. Post timestamps exclude arrivals
    /// after that boundary; the unique role/boundary key makes ticks idempotent.
    pub(crate) fn sweep_alerts(&self) -> Result<(), StoreError> {
        let boundary = self.now().0.div_euclid(600_000) * 600_000;
        self.joined(|| {
            self.clear_closed_alerts()?;
            let mut stmt = self.conn.prepare(
                "SELECT d.role, d.post FROM alert_delivery d JOIN posts p ON p.id = d.post
                 WHERE d.batched = 1 AND d.answered_by IS NULL AND p.at <= ?1
                 AND NOT EXISTS (SELECT 1 FROM alert_batch_members m JOIN alert_batches b ON b.id = m.batch
                   WHERE m.post = d.post AND (b.ended_at IS NULL OR b.ended_at > ?1))
                 AND NOT EXISTS (SELECT 1 FROM role_batch_members m JOIN role_batches b ON b.id = m.batch
                   WHERE m.kind = 'alert' AND m.item = d.post AND b.ended_at IS NULL) ORDER BY d.role, d.post")?;
            let pending = stmt.query_map([boundary], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            drop(stmt);
            let mut roles = std::collections::BTreeMap::<String, Vec<i64>>::new();
            for (role, post) in pending {
                if self.batch_alert_current(post)? {
                    roles.entry(role).or_default().push(post);
                }
            }
            for (role, posts) in roles {
                if !self.routing.activating.contains_key(&role) || self.routing.unbudgeted.contains(&role) {
                    continue;
                }
                let batch = self.create_alert_batch(&role, boundary, &posts)?;
                let subject = Subject::of(SubjectKind::Alerts, Some(batch));
                let exists: bool = self.conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM activations WHERE role = ?1 AND subject_kind = 'alerts' AND subject_id = ?2)",
                    params![role, batch.to_string()], |r| r.get(0))?;
                if !exists && !self.alert_batch_members(batch)?.is_empty() {
                    self.queue_activation(&role, subject, None, false, "yardd")?;
                }
            }
            Ok(())
        })
    }

    /// Delivery does not resolve an alert: closed tickets must also clear
    /// alerts whose recipients already replied.
    pub(in crate::store) fn clear_closed_alerts(&self) -> Result<(), StoreError> {
        let closed = self
            .conn
            .prepare(
                "SELECT d.post FROM alert_delivery d JOIN posts p ON p.id = d.post
                 JOIN tickets t ON t.id = p.ticket WHERE t.state = 'closed'",
            )?
            .query_map([], |row| row.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        for post in closed {
            self.batch_alert_current(post)?;
        }
        Ok(())
    }

    pub(in crate::store) fn batch_alert_current(&self, post: i64) -> Result<bool, StoreError> {
        let p = self.post(post)?;
        // The alert's own post and each routing copy lead to its key.
        let root = p.topic.unwrap_or(post);
        let key = match self.alert_of_post(root)? {
            Some(alert) => Some(alert.key),
            None => self
                .conn
                .query_row(
                    "SELECT key FROM alert_copies WHERE post = ?1",
                    [root],
                    |row| row.get(0),
                )
                .optional()?,
        };
        // An alert that counts other work outlives its first ticket.
        let open = match &key {
            Some(key) => self.open_alert(key)?,
            None => None,
        };
        let shared = match open {
            Some(alert) => self.alert_work_count(alert.id)? > 1,
            None => false,
        };
        if let Some(ticket) = p.ticket
            && !shared
            && self.ticket(ticket)?.state == TicketState::Closed
        {
            if let Some(key) = key {
                self.end_alerts(&key, "The alert's ticket closed.")?;
            }
            self.close_if_open(post, "The alert's ticket closed.")?;
            return Ok(false);
        }
        // Recheck the cause even after a reply: replying never resolves it.
        let current = self.alert_current(Subject::of(SubjectKind::Post, Some(post)))?;
        Ok(current && !self.alert_delivery_answered(post)?)
    }

    /// Recheck only frozen members, without replacing or enlarging the batch.
    pub(crate) fn current_alert_batch_members(&self, batch: i64) -> Result<Vec<i64>, StoreError> {
        let mut current = Vec::new();
        for post in self.alert_batch_members(batch)? {
            if self.batch_alert_current(post)? {
                current.push(post);
            }
        }
        Ok(current)
    }
    /// Register a yardd alert for a role, preserving any explicit reply that
    /// predates registration. Returns false for a post that is not such an alert.
    /// Immediate alerts ([`Self::immediate_alert`]) remain registered but are
    /// marked non-batched.
    pub(crate) fn track_alert_delivery(&self, post: i64, role: &str) -> Result<bool, StoreError> {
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
    pub(crate) fn create_alert_batch(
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
    pub(crate) fn alert_batch_members(&self, batch: i64) -> Result<Vec<i64>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT post FROM alert_batch_members WHERE batch = ?1 ORDER BY post")?;
        Ok(stmt
            .query_map([batch], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Reply-only delivery state; resolution is independent and is not changed.
    pub(crate) fn alert_delivery_answered(&self, post: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM alert_delivery WHERE post = ?1
             AND answered_by IS NOT NULL)",
            [post],
            |row| row.get(0),
        )?)
    }

    /// End for any outcome, including restart recovery. Unanswered members can
    /// enter a later sweep; historical membership is never removed or rebuilt.
    pub(crate) fn end_alert_batch(&self, batch: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE alert_batches SET ended_at = COALESCE(ended_at, ?2) WHERE id = ?1",
            params![batch, self.now().0],
        )?;
        Ok(())
    }
}
