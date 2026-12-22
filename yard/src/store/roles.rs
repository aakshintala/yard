//! Role status: what each role says it is doing and waits on, for the
//! console's role sheets, and whether its jobs run, are stuck or are idle.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::posts::{COLUMNS, row_post};
use super::{Post, PostKind, Store, StoreError};
use crate::types::Timestamp;

/// How long a job may stay queued, with none of its role's running, before
/// the role is stuck.
const STUCK_QUEUED_MS: i64 = 10 * 60 * 1000;

/// What a role's jobs say of it (console-api.md, `direct[].state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RoleState {
    Working,
    Idle,
    Stuck,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoleStatus {
    pub name: String,
    /// The one line the role set.
    pub doing: String,
    /// When it set that line. Setting the same line again keeps the time.
    pub since: Timestamp,
    /// What it waits on, as it wrote them.
    pub waiting: Vec<String>,
}

impl Store {
    /// `role`'s state from its activations, each read by index: any running
    /// is working, else stuck when the newest ended one failed or timed out
    /// or one has been queued too long, else idle.
    pub(crate) fn role_state(&self, role: &str) -> Result<RoleState, StoreError> {
        let (running, failed, queued): (bool, bool, Option<i64>) = self.conn.query_row(
            "SELECT
               EXISTS (SELECT 1 FROM activations WHERE role = ?1 AND state = 'running'),
               COALESCE((SELECT end_reason IN ('failed', 'timeout') FROM activations
                         INDEXED BY activations_role_ended
                         WHERE role = ?1 AND state = 'ended'
                         ORDER BY ended_at DESC, id DESC LIMIT 1), 0),
               (SELECT MIN(queued_at) FROM activations INDEXED BY activations_role_queued
                WHERE role = ?1 AND state = 'queued')",
            [role],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let waited = |at: i64| self.now().0 - at > STUCK_QUEUED_MS;
        Ok(if running {
            RoleState::Working
        } else if failed || queued.is_some_and(waited) {
            RoleState::Stuck
        } else {
            RoleState::Idle
        })
    }

    /// Set a role's status and return it. A name not in `roles` and a
    /// blank `doing` are refused.
    pub fn set_role_status(
        &self,
        roles: &[&str],
        name: &str,
        doing: &str,
        waiting: &[String],
    ) -> Result<RoleStatus, StoreError> {
        if !roles.contains(&name) {
            return Err(StoreError::UnknownRole(name.to_string()));
        }
        if doing.trim().is_empty() {
            return Err(StoreError::BlankDoing);
        }
        let tx = self.transaction()?;
        self.conn.execute(
            "INSERT INTO role_status (name, doing, since, waiting) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (name) DO UPDATE SET
                 since = CASE WHEN doing = excluded.doing THEN since ELSE excluded.since END,
                 doing = excluded.doing,
                 waiting = excluded.waiting",
            params![name, doing, self.now().0, serde_json::to_string(waiting)?],
        )?;
        let status = self.role_status(name)?;
        tx.commit()?;
        status.ok_or_else(|| StoreError::UnknownRole(name.to_string()))
    }

    /// A role's status; `None` until it sets one.
    pub fn role_status(&self, name: &str) -> Result<Option<RoleStatus>, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT doing, since, waiting FROM role_status WHERE name = ?1",
                [name],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((doing, since, waiting)) = row else {
            return Ok(None);
        };
        Ok(Some(RoleStatus {
            name: name.to_string(),
            doing,
            since: Timestamp(since),
            waiting: serde_json::from_str(&waiting)?,
        }))
    }

    /// The posts `sender` wrote at or after `since`, of the given kinds,
    /// newest first.
    pub fn posts_from(
        &self,
        sender: &str,
        since: Timestamp,
        kinds: &[PostKind],
    ) -> Result<Vec<Post>, StoreError> {
        let kinds: Vec<&str> = kinds.iter().map(|kind| kind.word()).collect();
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM posts
             WHERE sender = ?1 AND at >= ?2 AND kind IN (SELECT value FROM json_each(?3))
             ORDER BY id DESC"
        ))?;
        let rows = statement.query_map(
            params![sender, since.0, serde_json::to_string(&kinds)?],
            row_post,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::config::DEFAULT_ROLES;
    use crate::store::NewPost;
    use crate::store::testing::store;

    fn waiting(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn a_role_sets_its_status_and_the_same_line_keeps_its_time() {
        let (store, clock) = store();
        assert_eq!(store.role_status("flywheel").unwrap(), None);
        let first = store
            .set_role_status(
                &DEFAULT_ROLES,
                "flywheel",
                "holding t-56",
                &waiting(&["CI on t-41"]),
            )
            .unwrap();
        assert_eq!(first.since, Timestamp(1_000));
        clock.advance(Duration::from_secs(1));
        let same = store
            .set_role_status(&DEFAULT_ROLES, "flywheel", "holding t-56", &[])
            .unwrap();
        assert_eq!(same.since, Timestamp(1_000));
        assert!(same.waiting.is_empty());
        clock.advance(Duration::from_secs(1));
        let new = store
            .set_role_status(
                &DEFAULT_ROLES,
                "flywheel",
                "triaging",
                &waiting(&["a", "b"]),
            )
            .unwrap();
        assert_eq!(new.since, Timestamp(3_000));
        assert_eq!(store.role_status("flywheel").unwrap(), Some(new));
    }

    #[test]
    fn only_a_role_sets_a_status_and_never_a_blank_one() {
        let (store, _) = store();
        assert!(matches!(
            store.set_role_status(&DEFAULT_ROLES, "owner", "x", &[]),
            Err(StoreError::UnknownRole(name)) if name == "owner"
        ));
        assert!(matches!(
            store.set_role_status(&DEFAULT_ROLES, "surveyor", "  ", &[]),
            Err(StoreError::BlankDoing)
        ));
        assert_eq!(store.role_status("surveyor").unwrap(), None);
    }

    #[test]
    fn posts_from_reads_a_senders_kinds_since_a_time_newest_first() {
        let (store, clock) = store();
        let post = |sender: &str, kind: PostKind| {
            store
                .new_post(&NewPost {
                    sender: sender.to_string(),
                    addressee: Some("all".to_string()),
                    kind,
                    ticket: None,
                    reply_to: None,
                    body: "x".to_string(),
                })
                .unwrap()
                .id
        };
        post("flywheel", PostKind::Post);
        clock.advance(Duration::from_secs(1));
        let report = post("flywheel", PostKind::Post);
        let later = post("flywheel", PostKind::Post);
        post("surveyor", PostKind::Alert);
        let alert = post("flywheel", PostKind::Alert);
        let ids = |kinds: &[PostKind]| -> Vec<i64> {
            let read = store
                .posts_from("flywheel", Timestamp(2_000), kinds)
                .unwrap();
            read.iter().map(|post| post.id).collect()
        };
        assert_eq!(
            ids(&[PostKind::Post, PostKind::Alert]),
            [alert, later, report]
        );
        assert_eq!(ids(&[PostKind::Alert]), [alert]);
    }
}
