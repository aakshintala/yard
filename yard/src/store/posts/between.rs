//! The threads between roles (console-api.md, Read endpoints,
//! `GET /api/topics`, `between=roles`): the one query both that read and
//! `yard topic list --between roles` page through.
//!
//! Edit it for: which threads count as between roles, their order or their
//! page.

use super::*;

/// Threads between roles to a page.
pub const BETWEEN_PAGE: usize = 50;

/// A page of threads between roles, newest latest post first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BetweenPage {
    /// Each thread's root and the id of its latest post that is not an
    /// `event`.
    pub threads: Vec<(i64, i64)>,
    /// The latest post's id of the page's last thread; `None` at the end.
    pub next_before: Option<i64>,
}

impl Store {
    /// The threads the owner is not subscribed to that hold a post by one
    /// of `roles` other than an `event`, ordered by the id of each one's
    /// latest post that is not an `event`, highest first, [`BETWEEN_PAGE`]
    /// to a page. `before` gives those whose latest post is lower. Post ids
    /// only grow, so no two threads tie, and a thread that gets a post
    /// between two pages moves above the cursor: it is not given twice.
    pub fn between_roles(
        &self,
        roles: &[&str],
        before: Option<i64>,
    ) -> Result<BetweenPage, StoreError> {
        self.between_roles_where(roles, before, |_| Ok(true))
    }

    /// [`Store::between_roles`] limited to the threads whose root `keep`
    /// accepts. The limit comes before the page is cut, so a page holds up
    /// to [`BETWEEN_PAGE`] of the threads kept.
    pub fn between_roles_where(
        &self,
        roles: &[&str],
        before: Option<i64>,
        mut keep: impl FnMut(i64) -> Result<bool, StoreError>,
    ) -> Result<BetweenPage, StoreError> {
        let roles = serde_json::to_string(roles)?;
        let mut statement = self.conn.prepare(
            "SELECT COALESCE(p.topic, p.id) AS root, MAX(p.id) AS latest
               FROM posts p
              WHERE p.kind NOT IN ('event', 'closed')
                AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = COALESCE(p.topic, p.id))
                AND NOT EXISTS (SELECT 1 FROM subscriptions s
                                 WHERE s.topic = COALESCE(p.topic, p.id) AND s.name = ?1)
              GROUP BY root
             HAVING MAX(p.sender IN (SELECT value FROM json_each(?2))) = 1
                AND (?3 IS NULL OR MAX(p.id) < ?3)
              ORDER BY latest DESC",
        )?;
        let rows = statement.query_map(params![OWNER, roles, before], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut threads: Vec<(i64, i64)> = Vec::new();
        for row in rows {
            let (root, latest) = row?;
            if keep(root)? {
                threads.push((root, latest));
                if threads.len() > BETWEEN_PAGE {
                    break;
                }
            }
        }
        let more = threads.len() > BETWEEN_PAGE;
        threads.truncate(BETWEEN_PAGE);
        let next_before = match more {
            true => threads.last().map(|(_, latest)| *latest),
            false => None,
        };
        Ok(BetweenPage {
            threads,
            next_before,
        })
    }
}
