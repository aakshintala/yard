//! The threads between roles (console-api.md, Read endpoints,
//! `GET /api/topics`, `between=roles`): the one query both that read and
//! `yard topic list --between roles` page through.
//!
//! Edit it for: which threads count as between roles, their order or their
//! page.

use super::*;
use rusqlite::OptionalExtension;

/// Threads between roles to a page.
pub const BETWEEN_PAGE: usize = 50;

/// A page of threads between roles, newest latest post first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BetweenPage {
    /// Each thread's root and the id of its latest post that is not an
    /// `event`.
    pub(crate) threads: Vec<(i64, i64)>,
    /// The latest post's id of the page's last thread; `None` at the end.
    pub(crate) next_before: Option<i64>,
}

/// Filters applied before reading topic payloads.
#[derive(Default)]
pub(crate) struct BetweenFilter<'a> {
    pub(crate) before: Option<i64>,
    pub(crate) work: Option<&'a str>,
    pub(crate) role: Option<&'a str>,
    pub(crate) ticket: Option<i64>,
    pub(crate) general: bool,
    pub(crate) needs: bool,
}

impl Store {
    /// The threads the owner is not subscribed to that hold a post by one
    /// of `roles` other than an `event`, ordered by the id of each one's
    /// latest post that is not an `event`, highest first, [`BETWEEN_PAGE`]
    /// to a page. `before` gives those whose latest post is lower. Post ids
    /// only grow, so no two threads tie, and a thread that gets a post
    /// between two pages moves above the cursor: it is not given twice.
    pub(crate) fn between_roles(
        &self,
        roles: &[&str],
        before: Option<i64>,
    ) -> Result<BetweenPage, StoreError> {
        self.between_roles_filtered(
            roles,
            &BetweenFilter {
                before,
                ..Default::default()
            },
            |_| Ok(true),
        )
    }

    /// [`Store::between_roles`] limited to the threads whose root `keep`
    /// accepts. The limit comes before the page is cut, so a page holds up
    /// to [`BETWEEN_PAGE`] of the threads kept.
    pub(crate) fn between_roles_filtered(
        &self,
        roles: &[&str],
        filter: &BetweenFilter<'_>,
        mut keep: impl FnMut(i64) -> Result<bool, StoreError>,
    ) -> Result<BetweenPage, StoreError> {
        let roles = serde_json::to_string(roles)?;
        let place = if let Some(work) = filter.work {
            let id: Option<i64> = self
                .conn
                .query_row("SELECT id FROM works WHERE slug = ?1", [work], |row| {
                    row.get(0)
                })
                .optional()?;
            match id {
                Some(id) => format!("w:{id}"),
                None => {
                    return Ok(BetweenPage {
                        threads: Vec::new(),
                        next_before: None,
                    });
                }
            }
        } else if filter.general {
            "none".to_string()
        } else {
            String::new()
        };
        if filter.role == Some("") || (filter.general && filter.work.is_some()) {
            return Ok(BetweenPage {
                threads: Vec::new(),
                next_before: None,
            });
        }
        let from = if filter.needs {
            "live_roots live CROSS JOIN between_keys k ON k.root = live.root CROSS JOIN posts r ON r.id = k.root"
        } else if filter.ticket.is_some() {
            "posts r INDEXED BY topic_roots_ticket CROSS JOIN between_keys k ON k.root = r.id"
        } else {
            "between_keys k CROSS JOIN posts r ON r.id = k.root"
        };
        let ticket_clause = if filter.ticket.is_some() {
            "r.topic IS NULL AND r.ticket = ?4"
        } else {
            "?4 IS NULL"
        };
        let sql = format!("SELECT k.root, k.last_id FROM {from}
             WHERE k.member = ?1 AND k.place = ?2 AND k.last_id < ?3
               AND {ticket_clause}
               AND ((r.kind NOT IN ('event', 'closed') AND r.sender IN (SELECT value FROM json_each(?5)))
                 OR EXISTS (SELECT 1 FROM posts p WHERE p.topic = k.root
                    AND p.kind NOT IN ('event', 'closed') AND p.sender IN (SELECT value FROM json_each(?5))))
             ORDER BY k.last_id DESC LIMIT 51");
        let mut statement = self.conn.prepare(&sql)?;
        let mut cursor = filter.before.unwrap_or(i64::MAX);
        let mut threads: Vec<(i64, i64)> = Vec::new();
        loop {
            let rows = statement
                .query_map(
                    params![
                        filter.role.unwrap_or(""),
                        place,
                        cursor,
                        filter.ticket,
                        roles
                    ],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                )?
                .collect::<Result<Vec<_>, _>>()?;
            let count = rows.len();
            for (root, latest) in rows {
                cursor = latest;
                if keep(root)? {
                    threads.push((root, latest));
                    if threads.len() > BETWEEN_PAGE {
                        break;
                    }
                }
            }
            if count < 51 || threads.len() > BETWEEN_PAGE {
                break;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewWork, YARDD};

    fn post(store: &Store, sender: &str, to: &str, kind: PostKind, reply_to: Option<i64>) -> i64 {
        store
            .new_post(&NewPost {
                sender: sender.into(),
                addressee: reply_to.is_none().then(|| to.into()),
                kind,
                ticket: None,
                reply_to,
                body: "A post".into(),
            })
            .unwrap()
            .id
    }

    fn check_keys(store: &Store) {
        let difference: i64 = store.conn.query_row(
            "SELECT (SELECT COUNT(*) FROM (SELECT * FROM between_keys EXCEPT SELECT * FROM between_keys_now)) + (SELECT COUNT(*) FROM (SELECT * FROM between_keys_now EXCEPT SELECT * FROM between_keys))",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(difference, 0);
    }

    #[test]
    fn between_keys_follow_posts_subscriptions_and_placement() {
        let (store, _) = crate::store::testing::store();
        let root = post(&store, "flywheel", "switchyard", PostKind::Post, None);
        check_keys(&store);
        let notice = post(&store, YARDD, "flywheel", PostKind::Alert, None);
        check_keys(&store);
        post(&store, "flywheel", "", PostKind::Post, Some(notice));
        check_keys(&store);
        store.subscribe_topic(root, OWNER).unwrap();
        check_keys(&store);
        store.unsubscribe_topic(root, OWNER).unwrap();
        check_keys(&store);
        store
            .open_work(&NewWork {
                slug: "work".into(),
                name: "Work".into(),
                scope: "Threads".into(),
                keeper: None,
                by: OWNER.into(),
            })
            .unwrap();
        store.place_topic(root, Some("work"), OWNER).unwrap();
        check_keys(&store);
        store.place_topic(root, None, OWNER).unwrap();
        check_keys(&store);
    }

    #[test]
    fn between_pages_match_full_history_reference() {
        let (store, _) = crate::store::testing::store();
        for n in 0..120 {
            let root = post(
                &store,
                if n % 3 == 0 { YARDD } else { "flywheel" },
                "switchyard",
                if n % 3 == 0 {
                    PostKind::Alert
                } else {
                    PostKind::Post
                },
                None,
            );
            if n % 5 == 0 {
                store.subscribe_topic(root, OWNER).unwrap();
            }
            if n % 7 == 0 {
                post(&store, "switchyard", "", PostKind::Post, Some(root));
            }
        }
        let reference: Vec<(i64, i64)> = store.conn.prepare(
            "SELECT COALESCE(p.topic,p.id), MAX(p.id) FROM posts p WHERE p.kind NOT IN ('event','closed') AND EXISTS (SELECT 1 FROM topic_roots t WHERE t.root = COALESCE(p.topic,p.id)) AND NOT EXISTS (SELECT 1 FROM subscriptions s WHERE s.topic = COALESCE(p.topic,p.id) AND s.name = 'owner') GROUP BY COALESCE(p.topic,p.id) HAVING MAX(p.sender IN ('flywheel','switchyard')) = 1 ORDER BY MAX(p.id) DESC"
        ).unwrap().query_map([], |row| Ok((row.get(0)?, row.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
        let mut actual = Vec::new();
        let mut before = None;
        loop {
            let page = store
                .between_roles(&["flywheel", "switchyard"], before)
                .unwrap();
            actual.extend(page.threads);
            match page.next_before {
                Some(next) => before = Some(next),
                None => break,
            }
        }
        assert_eq!(actual, reference);
    }
}
