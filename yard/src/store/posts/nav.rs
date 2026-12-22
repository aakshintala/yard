//! Metadata-only, streaming reads for console navigation. No post body,
//! card, event payload or reply vector is decoded to calculate a badge.
//! Edit it for: navigation counts and the candidate roots of Needs you.

use super::*;

/// One topic's navigation facts. Only this row is held while visiting the
/// board; callers fold it into one counter per channel or configured role.
pub(crate) struct TopicNav {
    pub root: i64,
    pub kind: PostKind,
    pub sender: String,
    pub work: Option<i64>,
    pub standing: Option<String>,
    pub subscribers: Vec<String>,
    pub tagged: bool,
    pub triage: bool,
    pub open: bool,
    pub owed: bool,
    pub unread: bool,
    pub waiting: bool,
    pub only_yardd: bool,
    pub open_alert: bool,
    pub last_at: i64,
}

// A topic's closing post. Keep the definition shared with Topic::new's
// SQL counterpart; answers to embedded questions do not close the root.
fn closed() -> String {
    format!("SELECT c.id FROM posts c WHERE c.topic = r.id AND {CLOSES} ORDER BY c.id DESC LIMIT 1")
}

// A question to the owner without an answer, or the undismissed alert at
// the root. The enclosing query excludes settled topics.
const OWED: &str = "EXISTS (
    SELECT 1 FROM posts q WHERE (q.id = r.id OR q.topic = r.id)
    AND q.addressee = 'owner' AND (
      (q.kind = 'question' AND NOT EXISTS (
        SELECT 1 FROM posts a WHERE a.topic = r.id AND a.kind = 'answer'
        AND COALESCE((SELECT z.id FROM posts z WHERE z.id = a.reply_to
                      AND z.topic = r.id AND z.kind = 'question'), r.id) = q.id))
      OR (q.id = r.id AND q.kind = 'alert' AND NOT EXISTS (
        SELECT 1 FROM posts d WHERE d.topic = r.id AND d.kind = 'event'
        AND ((d.sender = 'yardd' AND d.detail = 'card resolved')
          OR (d.sender = 'owner' AND d.detail = 'alert dismissed'))))))";

impl Store {
    /// Fold navigation facts one topic at a time. SQLite evaluates scalar
    /// predicates against indexed replies; Rust never reads their bodies.
    pub(crate) fn visit_topic_nav(
        &self,
        mut visit: impl FnMut(TopicNav) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT r.id, r.kind, r.sender, r.work,
             (SELECT json_group_array(name) FROM subscriptions WHERE topic = r.id),
             EXISTS (SELECT 1 FROM json_each(r.tags) WHERE value <> 'owner'),
             EXISTS (SELECT 1 FROM triage_notes WHERE post = r.id),
             NOT EXISTS ({closed}),
             NOT EXISTS ({closed}) AND {OWED},
             EXISTS (SELECT 1 FROM subscriptions WHERE topic = r.id AND name = 'owner')
               AND (EXISTS (
                 SELECT 1 FROM posts p WHERE (p.id = r.id OR p.topic = r.id)
                 AND p.kind NOT IN ('event', 'closed') AND p.sender <> 'owner'
                 AND p.id > COALESCE(({closed}), 0)
                 AND p.id > COALESCE((SELECT post FROM reads WHERE topic = (
                   CASE WHEN EXISTS (SELECT 1 FROM standing_topics WHERE topic = r.id)
                     AND EXISTS (SELECT 1 FROM posts parent WHERE parent.id = p.reply_to
                                 AND parent.topic = r.id AND parent.kind <> 'closed')
                   THEN (WITH RECURSIVE chain(id, parent) AS (
                       SELECT p.id, p.reply_to
                       UNION ALL SELECT a.id, a.reply_to FROM posts a JOIN chain ON a.id = chain.parent
                       WHERE a.topic = r.id AND a.kind <> 'closed' AND a.id < chain.id
                     ) SELECT id FROM chain ORDER BY id LIMIT 1)
                   ELSE r.id END)), (SELECT post FROM reads WHERE topic = r.id), 0))
                 OR EXISTS (
                   SELECT 1 FROM reactions x JOIN posts p ON p.id = x.post_id
                   WHERE (p.id = r.id OR p.topic = r.id) AND p.sender = 'owner' AND x.\"by\" <> 'owner'
                     AND x.at > COALESCE((SELECT at FROM reads WHERE topic = r.id), 0)
                     AND x.at > COALESCE((SELECT at FROM posts WHERE id = ({closed})), 0))),
             NOT EXISTS (SELECT 1 FROM subscriptions s WHERE s.topic = r.id AND s.name <> 'owner'
               AND EXISTS (SELECT 1 FROM posts p WHERE (p.id = r.id OR p.topic = r.id)
                 AND p.kind NOT IN ('event', 'closed') AND p.sender <> s.name
                 AND (p.addressee = s.name OR EXISTS (SELECT 1 FROM json_each(p.tags) WHERE value = s.name))
                 AND p.id > COALESCE((SELECT MAX(o.id) FROM posts o WHERE (o.id = r.id OR o.topic = r.id)
                                     AND o.kind NOT IN ('event', 'closed') AND o.sender = s.name), 0))),
             NOT EXISTS (SELECT 1 FROM posts p WHERE (p.id = r.id OR p.topic = r.id)
                         AND p.kind NOT IN ('event', 'closed') AND p.sender <> 'yardd'),
             r.kind = 'alert' AND NOT EXISTS (SELECT 1 FROM posts d WHERE d.topic = r.id AND d.kind = 'event'
                 AND ((d.sender = 'yardd' AND d.detail = 'card resolved')
                   OR (d.sender = 'owner' AND d.detail = 'alert dismissed'))),
             (SELECT p.at FROM posts p WHERE (p.id = r.id OR p.topic = r.id)
              AND p.kind NOT IN ('event', 'closed') ORDER BY p.id DESC LIMIT 1),
             COALESCE((SELECT role FROM standing_topics WHERE topic = r.id),
                      (SELECT role FROM direct_splits WHERE root = r.id AND r.work IS NULL))
             FROM live_roots t CROSS JOIN posts r ON r.id = t.root ORDER BY r.id",
            closed = closed(),
        ))?;
        let rows = statement.query_map([], |row| {
            Ok(TopicNav {
                root: row.get(0)?,
                kind: parsed(row, 1)?,
                sender: row.get(2)?,
                work: row.get(3)?,
                subscribers: serde_json::from_str(&row.get::<_, String>(4)?).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        4,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?,
                tagged: row.get(5)?,
                triage: row.get(6)?,
                open: row.get(7)?,
                owed: row.get(8)?,
                unread: row.get(9)?,
                waiting: row.get(10)?,
                only_yardd: row.get(11)?,
                open_alert: row.get(12)?,
                last_at: row.get(13)?,
                standing: row.get(14)?,
            })
        })?;
        for row in rows {
            visit(row?)?;
        }
        Ok(())
    }

    /// Only roots that can wait on the owner, not every subscribed topic.
    pub(crate) fn owner_needs_roots(&self, subscribed_only: bool) -> Result<Vec<i64>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT r.id FROM live_roots t CROSS JOIN posts r ON r.id = t.root
             WHERE NOT EXISTS ({closed}) AND {OWED}
               AND (NOT ?1 OR EXISTS (SELECT 1 FROM subscriptions WHERE topic = r.id AND name = 'owner'))
             ORDER BY r.id", closed = closed(),
        ))?;
        Ok(statement
            .query_map([subscribed_only], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Open tickets whose review rounds the console folds. Only ids are
    /// retained: closed tickets and their bodies never enter Needs you.
    pub(crate) fn round_alert_tickets(&self) -> Result<Vec<TicketId>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT id FROM tickets WHERE state <> 'closed' ORDER BY id")?;
        Ok(statement
            .query_map([], |row| Ok(TicketId(row.get(0)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// A role's activity in one open Direct thread: working wins over a
    /// pickup. The latest owner's post and membership tests stay in SQL.
    pub(crate) fn nav_activity(
        &self,
        root: i64,
        role: &str,
    ) -> Result<Option<(u8, i64)>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self.conn.query_row(
            "SELECT state, since FROM (
               SELECT 0 AS state, MIN(COALESCE(started_at, queued_at)) AS since FROM activations a
               WHERE a.role = ?2 AND a.state = 'running' AND (
                 (a.subject_kind = 'topic' AND a.subject_id = CAST(?1 AS TEXT)) OR
                 (a.subject_kind = 'post' AND EXISTS (SELECT 1 FROM posts p
                   WHERE p.id = CAST(a.subject_id AS INTEGER) AND (p.id = ?1 OR p.topic = ?1)
                     AND p.kind NOT IN ('event', 'closed'))))
               HAVING COUNT(*) > 0
               UNION ALL
               SELECT 1, k.at FROM post_pickups k WHERE k.role = ?2
               AND k.post = (SELECT MAX(id) FROM posts WHERE (id = ?1 OR topic = ?1)
                             AND sender = 'owner' AND kind NOT IN ('event', 'closed'))
               AND NOT EXISTS (SELECT 1 FROM posts p WHERE (p.id = ?1 OR p.topic = ?1)
                               AND p.sender = ?2 AND p.id > k.post AND p.kind NOT IN ('event', 'closed'))
             ) ORDER BY state LIMIT 1",
            params![root, role], |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?)
    }
}
