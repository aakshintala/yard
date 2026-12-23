//! Indexed topic-page candidates and mark-all-read candidates. Payloads are
//! read only after the page's metadata filters have selected a root.

use super::*;
use rusqlite::OptionalExtension;

/// Metadata filters applied before loading any topic payload. The console
/// still applies its exact predicates, fetching another chunk when needed.
pub(crate) struct TopicPage<'a> {
    pub mine: bool,
    pub work: Option<&'a str>,
    pub role: Option<&'a str>,
    pub ticket: Option<Option<TicketId>>,
    pub general: bool,
    pub roles: &'a [&'a str],
    pub closed: bool,
    pub started: bool,
    pub before: Option<i64>,
    pub limit: usize,
}

/// Batched facts for a non-standing Direct row (which has no channel).
pub(crate) struct DirectTopic {
    pub topic: Topic,
    pub key: Option<String>,
    pub read: Option<(i64, i64)>,
    pub reacted: Option<i64>,
    pub triage_note: bool,
}

impl Store {
    /// The current title of each of `tickets`, by its number, in one
    /// statement; none is run when it names none.
    pub(crate) fn ticket_titles(
        &self,
        tickets: &[i64],
    ) -> Result<HashMap<i64, String>, StoreError> {
        if tickets.is_empty() {
            return Ok(HashMap::new());
        }
        self.conn
            .prepare("SELECT id, title FROM tickets WHERE id IN (SELECT value FROM json_each(?1))")?
            .query_map([serde_json::to_string(tickets)?], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()
            .map_err(StoreError::from)
    }

    /// Load a keyed Direct page in five indexed statements, rather than a
    /// separate set of lookups for every row. A page whose roots name a
    /// ticket takes one more, for the titles. Standing topics use their
    /// richer thread marks and are handled separately by the caller.
    pub(crate) fn direct_topics(&self, roots: &[i64]) -> Result<Vec<DirectTopic>, StoreError> {
        let ids = serde_json::to_string(roots)?;
        let select = "SELECT value FROM json_each(?1)";
        let root_posts = self
            .conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM posts WHERE id IN ({select}) ORDER BY id"
            ))?
            .query_map([&ids], row_post)?
            .collect::<Result<Vec<_>, _>>()?;
        let replies = self.conn.prepare(&format!("SELECT {COLUMNS} FROM posts WHERE topic IN ({select}) AND kind <> 'closed' ORDER BY topic, id"))?
            .query_map([&ids], row_post)?.collect::<Result<Vec<_>, _>>()?;
        let mut subscriptions: HashMap<i64, Vec<(String, Timestamp)>> = HashMap::new();
        for row in self.conn.prepare(&format!("SELECT topic, name, since FROM subscriptions WHERE topic IN ({select}) ORDER BY topic, since, name"))?
            .query_map([&ids], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, Timestamp(row.get(2)?))))? {
            let (root, name, since) = row?;
            subscriptions.entry(root).or_default().push((name, since));
        }
        let mut facts = HashMap::new();
        for row in self
            .conn
            .prepare(&format!(
                "SELECT p.id, p.title, p.key, d.post, d.at,
            EXISTS (SELECT 1 FROM triage_notes n WHERE n.post = p.id)
            FROM posts p LEFT JOIN reads d ON d.topic = p.id WHERE p.id IN ({select})"
            ))?
            .query_map([&ids], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, bool>(5)?,
                ))
            })?
        {
            let (root, title, key, post, at, triage) = row?;
            facts.insert(root, (title, key, post.zip(at), triage));
        }
        let named: Vec<i64> = root_posts
            .iter()
            .filter_map(|root| root.ticket.map(|ticket| ticket.0))
            .collect();
        let ticket_titles = self.ticket_titles(&named)?;
        let mut reacted = HashMap::new();
        for row in self
            .conn
            .prepare(&format!(
                "SELECT r.id,
            (SELECT MAX(x.at) FROM posts p JOIN reactions x ON x.post_id = p.id
             WHERE (p.id = r.id OR p.topic = r.id) AND p.sender = 'owner' AND x.\"by\" <> 'owner')
            FROM posts r WHERE r.id IN ({select})"
            ))?
            .query_map([&ids], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
            })?
        {
            let (root, at) = row?;
            if let Some(at) = at {
                reacted.insert(root, at);
            }
        }
        let mut replies_by_root: HashMap<i64, Vec<Post>> = HashMap::new();
        for reply in replies {
            let Some(topic) = reply.topic else { continue };
            replies_by_root.entry(topic).or_default().push(reply);
        }
        Ok(root_posts
            .into_iter()
            .filter_map(|root| {
                let id = root.id;
                let ticket = root.ticket;
                let (title, key, read, triage_note) = facts.remove(&id)?;
                let mut topic = Topic::new(
                    root,
                    replies_by_root.remove(&id).unwrap_or_default(),
                    subscriptions.remove(&id).unwrap_or_default(),
                );
                topic.stored_title = title;
                topic.ticket_title = ticket.and_then(|t| ticket_titles.get(&t.0).cloned());
                Some(DirectTopic {
                    topic,
                    key,
                    read,
                    reacted: reacted.remove(&id),
                    triage_note,
                })
            })
            .collect())
    }

    /// Only subscribed historical roots whose mark can move. The partial
    /// index excludes settled history already at its newest visible post.
    pub(crate) fn behind_topic_roots(&self) -> Result<Vec<i64>, StoreError> {
        Ok(self.conn.prepare("SELECT root FROM topic_last WHERE owner_sub = 1 AND last_id > read_id ORDER BY root")?
            .query_map([], |row| row.get(0))?.collect::<Result<_, _>>()?)
    }

    /// A Direct page is ordered by its roots, not by all historical posts.
    pub(crate) fn direct_page(
        &self,
        role: &str,
        before: Option<i64>,
        limit: usize,
    ) -> Result<Vec<i64>, StoreError> {
        Ok(self.conn.prepare("SELECT root FROM topic_last WHERE direct_role = ?1 AND root < ?2 ORDER BY root DESC LIMIT ?3")?
            .query_map(params![role, before.unwrap_or(i64::MAX), limit as i64], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    fn topic_page_keyed(&self, page: &TopicPage<'_>) -> Result<Vec<(i64, i64)>, StoreError> {
        if (page.general && page.work.is_some()) || page.role == Some("") {
            return Ok(Vec::new());
        }
        let member = page.role.unwrap_or("");
        let mut places = vec![String::new()];
        if let Some(work) = page.work {
            let id: Option<i64> = self
                .conn
                .query_row("SELECT id FROM works WHERE slug = ?1", [work], |row| {
                    row.get(0)
                })
                .optional()?;
            let Some(id) = id else { return Ok(Vec::new()) };
            places = vec![format!("w:{id}")];
        } else if page.general {
            places = vec!["g".into()];
            let mut stmt = self.conn.prepare("WITH RECURSIVE p(place) AS (SELECT MIN(place) FROM topic_page_keys WHERE member = ?1 AND place >= 'd:' AND place < 'd;' UNION ALL SELECT (SELECT MIN(place) FROM topic_page_keys WHERE member = ?1 AND place > p.place AND place < 'd;') FROM p WHERE place IS NOT NULL) SELECT place FROM p WHERE place IS NOT NULL")?;
            for place in stmt.query_map([member], |row| row.get::<_, String>(0))? {
                let place = place?;
                if !page.roles.contains(&place[2..].as_ref()) {
                    places.push(place);
                }
            }
        }
        let key = if page.started {
            "root"
        } else if page.closed {
            "closed_id"
        } else {
            "last_id"
        };
        let stream = format!(
            "SELECT root, {key} FROM topic_page_keys WHERE member = ? AND place = ? AND mine = ? AND {key} < ? {} ORDER BY {key} DESC LIMIT ?",
            if page.closed {
                "AND closed_id IS NOT NULL"
            } else {
                ""
            }
        );
        let mut streams = Vec::new();
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        for place in places {
            for mine in if page.mine && page.work.is_none() {
                &[1_i64][..]
            } else {
                &[0_i64, 1][..]
            } {
                streams.push(format!("SELECT * FROM ({stream})"));
                args.extend([
                    member.to_string().into(),
                    place.clone().into(),
                    (*mine).into(),
                    page.before.unwrap_or(i64::MAX).into(),
                    (page.limit as i64).into(),
                ]);
            }
        }
        let sql = format!("{} ORDER BY 2 DESC LIMIT ?", streams.join(" UNION ALL "));
        args.push((page.limit as i64).into());
        Ok(self
            .conn
            .prepare(&sql)?
            .query_map(rusqlite::params_from_iter(args), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// Roots below a strict post-id cursor, newest first. All row and
    /// channel filters that can exclude historical roots run in SQL.
    pub(crate) fn topic_page(&self, page: &TopicPage<'_>) -> Result<Vec<(i64, i64)>, StoreError> {
        if page.ticket == Some(None) {
            return Ok(Vec::new());
        }
        if page.ticket.is_none() {
            return self.topic_page_keyed(page);
        }
        let key = if page.started {
            "l.root"
        } else if page.closed {
            "l.closed_id"
        } else {
            "l.last_id"
        };
        let mut sql = format!(
            "SELECT l.root, {key} FROM posts r INDEXED BY topic_roots_ticket CROSS JOIN topic_last l ON l.root = r.id WHERE r.topic IS NULL AND {key} < ?"
        );
        let mut args: Vec<rusqlite::types::Value> = vec![page.before.unwrap_or(i64::MAX).into()];
        if page.closed {
            sql.push_str(" AND l.closed_id IS NOT NULL");
        }
        if let Some(work) = page.work {
            sql.push_str(" AND l.work = (SELECT id FROM works WHERE slug = ?)");
            args.push(work.to_string().into());
        } else if page.mine {
            sql.push_str(" AND l.owner_sub = 1");
        }
        if let Some(role) = page.role {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM subscriptions m WHERE m.topic = l.root AND m.name = ?)",
            );
            args.push(role.to_string().into());
        }
        if let Some(ticket) = page.ticket {
            match ticket {
                Some(ticket) => {
                    sql.push_str(" AND r.ticket = ?");
                    args.push(ticket.0.into());
                }
                None => sql.push_str(" AND 0"),
            }
        }
        if page.general {
            sql.push_str(" AND l.work IS NULL AND NOT EXISTS (SELECT 1 FROM standing_topics s WHERE s.topic = l.root)");
            if !page.roles.is_empty() {
                sql.push_str(" AND (l.direct_role IS NULL OR l.direct_role NOT IN (");
                sql.push_str(&vec!["?"; page.roles.len()].join(","));
                sql.push_str("))");
                args.extend(page.roles.iter().map(|role| (*role).to_string().into()));
            }
            // Ended notices with owner_sub=1 have already left this set.
            // Non-owner roots still get the exact check in the caller.
            sql.push_str(" AND (l.owner_sub = 0 OR l.direct_role IS NOT NULL OR EXISTS (SELECT 1 FROM console_general_last g WHERE g.root = l.root))");
        }
        sql.push_str(&format!(" ORDER BY {key} DESC LIMIT ?"));
        args.push((page.limit as i64).into());
        Ok(self
            .conn
            .prepare(&sql)?
            .query_map(rusqlite::params_from_iter(args), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::store::YARDD;

    fn check(store: &Store) {
        let difference: i64 = store.conn.query_row(
            "SELECT (SELECT COUNT(*) FROM (SELECT * FROM topic_page_keys EXCEPT SELECT * FROM topic_page_keys_now)) + (SELECT COUNT(*) FROM (SELECT * FROM topic_page_keys_now EXCEPT SELECT * FROM topic_page_keys))",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(difference, 0, "page keys differ from recompute");
        let mut stmt = store
            .conn
            .prepare("SELECT root, last_id, closed_id, read_id FROM topic_last ORDER BY root")
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .unwrap();
        for row in rows {
            let (root, last, closed, read) = row.unwrap();
            let topic = store.topic(root).unwrap();
            let newest = topic
                .replies
                .iter()
                .rev()
                .find(|post| post.kind != PostKind::Event)
                .unwrap_or(&topic.root)
                .id;
            let settled = topic
                .replies
                .iter()
                .rev()
                .find(|post| {
                    resolves(post)
                        || (post.kind == PostKind::Answer
                            && !topic.replies.iter().any(|q| {
                                q.id == post.reply_to.unwrap_or(0) && q.kind == PostKind::Question
                            }))
                })
                .map(|post| post.id);
            assert_eq!(
                (last, closed, read),
                (
                    newest,
                    settled,
                    store.read_of(root).unwrap().map_or(0, |(id, _)| id)
                ),
                "root {root}"
            );
        }
    }

    fn post(store: &Store, kind: PostKind, reply: Option<i64>) -> i64 {
        store
            .new_post(&NewPost {
                sender: if kind == PostKind::Question {
                    "role"
                } else {
                    OWNER
                }
                .into(),
                addressee: reply.is_none().then(|| {
                    if kind == PostKind::Question {
                        OWNER
                    } else {
                        "role"
                    }
                    .into()
                }),
                kind,
                reply_to: reply,
                ticket: None,
                body: "A post".into(),
            })
            .unwrap()
            .id
    }

    #[test]
    fn migration_backfills_existing_topics() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        for (name, sql) in crate::store::MIGRATIONS {
            if *name == "202612212011_topic_pages" {
                break;
            }
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch("INSERT INTO posts (id, at, sender, addressee, kind, body) VALUES (1, 1, 'owner', 'all', 'post', 'Root');
            INSERT INTO topic_roots VALUES (1);
            INSERT INTO posts (id, at, sender, addressee, kind, body, topic) VALUES (2, 2, 'role', 'all', 'post', 'Reply', 1);
            INSERT INTO posts (id, at, sender, addressee, kind, body, topic, detail) VALUES (3, 3, 'yardd', 'all', 'event', 'Resolved', 1, 'card resolved');
            INSERT INTO reads (topic, post, at) VALUES (1, 2, 4);
            INSERT INTO posts (id, at, sender, addressee, kind, body) VALUES (4, 4, 'owner', 'all', 'post', 'Empty');
            INSERT INTO topic_roots VALUES (4);").unwrap();
        let (_, sql) = crate::store::MIGRATIONS
            .iter()
            .find(|(name, _)| *name == "202612212011_topic_pages")
            .unwrap();
        conn.execute_batch(sql).unwrap();
        let rows: Vec<(i64, Option<i64>, i64)> = conn
            .prepare("SELECT last_id, closed_id, read_id FROM topic_last ORDER BY root")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(rows, vec![(2, Some(3), 2), (4, None, 0)]);
    }

    #[test]
    fn reading_joins_one_snapshot_and_rolls_back_errors() {
        let (store, _) = crate::store::testing::store();
        assert!(store.conn.is_autocommit());
        store
            .reading(|| {
                assert!(!store.conn.is_autocommit());
                store.reading(|| {
                    assert!(!store.conn.is_autocommit());
                    Ok(())
                })
            })
            .unwrap();
        assert!(store.conn.is_autocommit());
        let failed: Result<(), StoreError> = store.reading(|| {
            post(&store, PostKind::Post, None);
            Err(StoreError::Board("stop".into()))
        });
        assert!(failed.is_err());
        assert!(store.conn.is_autocommit());
        assert!(store.all_topics().unwrap().is_empty());
    }

    #[test]
    fn page_facts_follow_posts_closes_reopens_moves_and_reads() {
        let (store, _) = crate::store::testing::store();
        let a = post(&store, PostKind::Question, None);
        check(&store);
        let b = post(&store, PostKind::Post, None);
        store
            .conn
            .execute(
                "INSERT INTO subscriptions (topic, name, since) VALUES (?1, 'extra', 1)",
                [b],
            )
            .unwrap();
        check(&store);
        store
            .conn
            .execute(
                "DELETE FROM subscriptions WHERE topic = ?1 AND name = 'extra'",
                [b],
            )
            .unwrap();
        check(&store);
        store
            .open_work(&crate::store::NewWork {
                slug: "test".into(),
                name: "Test".into(),
                scope: "Threads".into(),
                keeper: None,
                by: OWNER.into(),
            })
            .unwrap();
        store.place_topic(b, Some("test"), OWNER).unwrap();
        check(&store);
        store.place_topic(b, None, OWNER).unwrap();
        check(&store);
        store
            .conn
            .execute("UPDATE posts SET tags = '[\"role\"]' WHERE id = ?1", [b])
            .unwrap();
        store
            .conn
            .execute("INSERT INTO triage_notes (post) VALUES (?1)", [b])
            .unwrap();
        check(&store);
        let reply = post(&store, PostKind::Post, Some(a));
        check(&store);
        store.mark_read(a, reply).unwrap();
        check(&store);
        let newer = post(&store, PostKind::Post, Some(a));
        store.mark_read(a, newer).unwrap();
        check(&store);
        let deleted = post(&store, PostKind::Post, Some(a));
        store
            .conn
            .execute("DELETE FROM post_recipients WHERE post = ?1", [deleted])
            .unwrap();
        store
            .conn
            .execute("DELETE FROM posts WHERE id = ?1", [deleted])
            .unwrap();
        check(&store);
        let answer = post(&store, PostKind::Answer, Some(a));
        check(&store);
        store
            .conn
            .execute("UPDATE posts SET kind = 'post' WHERE id = ?1", [answer])
            .unwrap();
        check(&store);
        store.resolve_topic(a, YARDD, None).unwrap();
        check(&store);
        store
            .conn
            .execute(
                "UPDATE posts SET detail = NULL WHERE topic = ?1 AND kind = 'event'",
                [a],
            )
            .unwrap();
        check(&store);
        store
            .conn
            .execute(
                "UPDATE posts SET topic = ?1 WHERE id = ?2",
                params![b, reply],
            )
            .unwrap();
        check(&store);
        store.mark_read(b, reply).unwrap();
        check(&store);
        store
            .conn
            .execute("DELETE FROM reads WHERE topic = ?1", [a])
            .unwrap();
        check(&store);
    }
}
