//! Answer-seeking role posts waiting for the shared sweep (roles.md section 3).
//! Owns eligibility, per-recipient liveness and retry; routing stays in wake.rs.
use rusqlite::params;

use crate::store::{Post, PostKind, Store, StoreError, Subject, SubjectKind};

impl Store {
    /// Keep a role's ask for a boundary instead of starting its recipient.
    /// Answers, decisions and the owner's words never take this path.
    pub(in crate::store) fn wait_role_post(
        &self,
        post: &Post,
        role: &str,
    ) -> Result<bool, StoreError> {
        if self.routing.sweep.minutes == 0
            || self.owner_wake.get()
            || !self.is_role(&post.sender)
            || !matches!(post.kind, PostKind::Post | PostKind::Alert)
        {
            return Ok(false);
        }
        self.conn.execute(
            "INSERT OR IGNORE INTO post_waits (role, post, waiting_since) VALUES (?1, ?2, ?3)",
            params![role, post.id, self.now().0],
        )?;
        Ok(true)
    }

    pub(super) fn post_sweep_current(&self, post: i64, role: &str) -> Result<bool, StoreError> {
        let passed: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_batch_members m JOIN role_batches b ON b.id = m.batch WHERE m.kind = 'post' AND m.item = ?1 AND b.role = ?2 AND m.pass_why IS NOT NULL)",
            params![post, role], |row| row.get(0),
        )?;
        if passed {
            return Ok(false);
        }
        let ask = self.post(post)?;
        let root = ask.topic.unwrap_or(ask.id);
        let settled: bool = self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM posts c WHERE c.topic = ?1 AND c.id > ?2 AND {})",
                super::super::posts::settled()
            ),
            params![root, post],
            |row| row.get(0),
        )?;
        if settled {
            return Ok(false);
        }
        if let Some(ticket) = ask.ticket
            && self.ticket(ticket)?.state == crate::store::TicketState::Closed
        {
            return Ok(false);
        }
        Ok(!self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts WHERE sender = ?2 AND id > ?1
               AND (reply_to = ?1 OR topic = ?1))",
            params![post, role],
            |row| row.get::<_, bool>(0),
        )?)
    }

    pub(super) fn return_post(&self, post: i64, role: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO post_waits (role, post, waiting_since)
             SELECT ?1, ?2, ?3 WHERE (SELECT count(*) FROM role_batch_members m
               JOIN role_batches b ON b.id = m.batch
               WHERE m.kind = 'post' AND m.item = ?2 AND b.role = ?1
                 AND m.handed = 0 AND b.clean = 1) < 2",
            params![role, post, self.now().0],
        )?;
        Ok(())
    }

    pub(super) fn start_waiting_posts(&self) -> Result<(), StoreError> {
        let waiting = self
            .conn
            .prepare("SELECT role, post FROM post_waits ORDER BY waiting_since, post")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(String, i64)>, _>>()?;
        for (role, post) in waiting {
            if self.activating(&role).is_none() {
                continue;
            }
            self.joined(|| -> Result<(), StoreError> {
                if self.post_sweep_current(post, &role)? {
                    let ask = self.post(post)?;
                    self.queue_activation(
                        &role,
                        match ask.topic {
                            Some(root) => Subject::of(SubjectKind::Topic, Some(root)),
                            None => Subject::of(SubjectKind::Post, Some(post)),
                        },
                        ask.ticket,
                        false,
                        "yardd",
                    )?;
                }
                self.conn.execute(
                    "DELETE FROM post_waits WHERE role = ?1 AND post = ?2",
                    params![role, post],
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }
}
