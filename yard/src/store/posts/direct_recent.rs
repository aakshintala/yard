//! The recent posts of the owner's Direct with a role, for the first brief
//! of a new thread there (roles.md section 6, row 6; t-1928, rule 3).
//!
//! Holds: the read that picks them. It marks nothing shown, read or
//! answered.
//!
//! Edit it for: which posts of a Direct conversation a new thread may show.

use rusqlite::params;

use super::super::{Store, StoreError};
use super::{OWNER, Post};

/// What the other threads of a Direct conversation hold, seen from one of
/// its threads. A thread placed in a channel is not among them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirectRecent {
    /// The owner's newest top-level messages before the thread, newest
    /// first, each with the role's newest reply in its thread.
    pub messages: Vec<(Post, Option<Post>)>,
    /// Every post of the other threads, newest first, those of `messages`
    /// among them.
    pub posts: Vec<i64>,
}

impl Store {
    /// The recent posts of the owner's Direct with `role` outside the thread
    /// of `root`, with at most `messages` of the owner's messages. `None`
    /// when that thread is not Direct with `role`.
    pub fn direct_recent(
        &self,
        role: &str,
        root: i64,
        messages: usize,
    ) -> Result<Option<DirectRecent>, StoreError> {
        let here: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM topic_last WHERE root = ?1 AND direct_role = ?2)",
            params![root, role],
            |row| row.get(0),
        )?;
        if !here {
            return Ok(None);
        }
        let ids = |sql: &str, values: &[&dyn rusqlite::ToSql]| -> Result<Vec<i64>, StoreError> {
            let mut statement = self.conn.prepare(sql)?;
            let rows = statement.query_map(values, |row| row.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        };
        let tops = ids(
            "SELECT t.root FROM topic_last t JOIN posts p ON p.id = t.root
             WHERE t.direct_role = ?1 AND t.root < ?2 AND p.sender = ?3
             ORDER BY t.root DESC LIMIT ?4",
            params![role, root, OWNER, messages as i64],
        )?;
        let mut pairs = Vec::new();
        for top in tops {
            let reply = ids(
                "SELECT id FROM posts WHERE topic = ?1 AND sender = ?2
                   AND kind NOT IN ('event', 'closed')
                 ORDER BY id DESC LIMIT 1",
                params![top, role],
            )?;
            let reply = match reply.first() {
                Some(id) => Some(self.post(*id)?),
                None => None,
            };
            pairs.push((self.post(top)?, reply));
        }
        // The root of an old standing topic is yardd's and says nothing.
        let posts = ids(
            "SELECT t.root AS id FROM topic_last t
             WHERE t.direct_role = ?1 AND t.root <> ?2
               AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = t.root)
             UNION ALL
             SELECT p.id FROM topic_last t JOIN posts p ON p.topic = t.root
             WHERE t.direct_role = ?1 AND t.root <> ?2
               AND p.kind NOT IN ('event', 'closed')
             ORDER BY id DESC",
            params![role, root],
        )?;
        Ok(Some(DirectRecent {
            messages: pairs,
            posts,
        }))
    }
}
