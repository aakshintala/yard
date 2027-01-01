//! Metadata-only, streaming reads for console navigation. No post body,
//! card, event payload or reply vector is decoded to calculate a badge.
//! Edit it for: navigation counts and the candidate roots of Needs you.

use super::question_state::{SETTLED_ALONE, settled};
use super::*;
use crate::store::standup::TELLS_OWNER;

/// One topic's navigation facts. Only this row is held while visiting the
/// board; callers fold it into one counter per channel or configured role.
pub struct TopicNav {
    pub kind: PostKind,
    pub sender: String,
    pub work: Option<i64>,
    pub split_role: Option<String>,
    pub subscribers: Vec<String>,
    pub tagged: bool,
    pub triage: bool,
    pub open: bool,
    /// How many posts in it the owner owes: each open question, and the
    /// alert at its root.
    pub owed: usize,
    /// How many threads it counts as unread: each marked one, and one more
    /// when anything else in it is unread.
    pub unread: usize,
    /// How many of its threads the owner marked unread: itself, or those
    /// inside it.
    pub marked: usize,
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

// Whether the topic is settled: closed, and not reopened since.
fn is_settled() -> String {
    format!(
        "EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {})",
        settled()
    )
}

// How many questions to the owner are still open, and the undismissed alert
// at the root. A closed root is settled, whatever reopened its topic. The
// enclosing query excludes settled topics.
fn owed() -> String {
    format!(
        "(SELECT COUNT(*) FROM posts q WHERE (q.id = r.id OR q.topic = r.id)
    AND q.addressee = 'owner' AND (
      (q.kind = 'question' AND NOT EXISTS (
        SELECT 1 FROM posts a WHERE a.topic = r.id AND a.kind = 'answer'
        AND COALESCE((SELECT z.id FROM posts z WHERE z.id = a.reply_to
                      AND z.topic = r.id AND z.kind = 'question'), r.id) = q.id)
        AND NOT {SETTLED_ALONE}
        AND (q.id <> r.id OR NOT EXISTS ({closed})))
      OR (q.id = r.id AND q.kind = 'alert' AND NOT EXISTS (
        SELECT 1 FROM posts d WHERE d.topic = r.id AND d.kind = 'event'
        AND ((d.sender = 'yardd' AND d.detail = 'card resolved')
          OR (d.sender = 'owner' AND d.detail = 'alert dismissed'))))))",
        closed = closed()
    )
}

impl Store {
    /// Fold navigation facts one topic at a time. SQLite evaluates scalar
    /// predicates against indexed replies; Rust never reads their bodies.
    pub fn visit_topic_nav(
        &self,
        mut visit: impl FnMut(TopicNav) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT r.id, r.kind, r.sender, r.work,
             (SELECT json_group_array(name) FROM subscriptions WHERE topic = r.id),
             EXISTS (SELECT 1 FROM json_each(r.tags) WHERE value <> 'owner'),
             EXISTS (SELECT 1 FROM triage_notes WHERE post = r.id),
             NOT {settled},
             CASE WHEN {settled} THEN 0 ELSE {owed} END,
             (SELECT COUNT(*) FROM reads d CROSS JOIN posts p ON p.id = d.topic
                     WHERE d.marked IS NOT NULL AND COALESCE(p.topic, p.id) = r.id)
             + (EXISTS (SELECT 1 FROM subscriptions WHERE topic = r.id AND name = 'owner')
               AND (EXISTS (
                 SELECT 1 FROM posts p WHERE (p.id = r.id OR p.topic = r.id)
                 AND p.kind NOT IN ('event', 'closed') AND p.sender <> 'owner'
                 AND {TELLS_OWNER}
                 AND p.id > CASE WHEN EXISTS (SELECT 1 FROM standups s WHERE s.topic = r.id)
                   THEN 0 ELSE COALESCE(({closed}), 0) END
                 AND p.id > COALESCE((SELECT post FROM reads WHERE topic = r.id), 0)
                 AND NOT EXISTS (SELECT 1 FROM reads m WHERE m.marked IS NOT NULL
                   AND m.topic IN (p.id, r.id)))
                 OR EXISTS (
                   SELECT 1 FROM reactions x JOIN posts p ON p.id = x.post_id
                   WHERE (p.id = r.id OR p.topic = r.id) AND p.sender = 'owner' AND x.\"by\" <> 'owner'
                     AND x.at > COALESCE((SELECT at FROM reads WHERE topic = r.id), 0)
                     AND x.at > COALESCE((SELECT at FROM posts WHERE id = ({closed})), 0)
                     AND NOT EXISTS (SELECT 1 FROM reads m WHERE m.topic = r.id
                                     AND m.marked IS NOT NULL)))),
             NOT EXISTS (SELECT 1 FROM subscriptions s WHERE s.topic = r.id AND s.name <> 'owner'
               AND EXISTS (SELECT 1 FROM posts p WHERE (p.id = r.id OR p.topic = r.id)
                 AND p.kind NOT IN ('event', 'closed') AND p.turn = 0 AND p.sender <> s.name
                 AND (p.addressee = s.name OR EXISTS (SELECT 1 FROM json_each(p.tags) WHERE value = s.name))
                 AND p.id > COALESCE((SELECT MAX(o.id) FROM posts o WHERE (o.id = r.id OR o.topic = r.id)
                                     AND o.kind NOT IN ('event', 'closed') AND o.sender = s.name), 0))),
             NOT EXISTS (SELECT 1 FROM posts p WHERE (p.id = r.id OR p.topic = r.id)
                         AND p.kind NOT IN ('event', 'closed') AND p.turn = 0
                         AND p.sender <> 'yardd'),
             r.kind = 'alert' AND NOT EXISTS (SELECT 1 FROM posts d WHERE d.topic = r.id AND d.kind = 'event'
                 AND ((d.sender = 'yardd' AND d.detail = 'card resolved')
                   OR (d.sender = 'owner' AND d.detail = 'alert dismissed'))),
             (SELECT p.at FROM posts p WHERE (p.id = r.id OR p.topic = r.id)
              AND p.kind NOT IN ('event', 'closed') AND p.turn = 0 ORDER BY p.id DESC LIMIT 1),
             (SELECT role FROM direct_splits WHERE root = r.id AND r.work IS NULL),
             (SELECT COUNT(*) FROM reads d CROSS JOIN posts p ON p.id = d.topic
                     WHERE d.marked IS NOT NULL AND COALESCE(p.topic, p.id) = r.id)
             FROM live_roots t CROSS JOIN posts r ON r.id = t.root
             WHERE r.turn = 0 OR EXISTS (SELECT 1 FROM posts p WHERE p.topic = r.id
               AND p.kind NOT IN ('event', 'closed') AND p.turn = 0)
             ORDER BY r.id",
            closed = closed(), settled = is_settled(), owed = owed(),
        ))?;
        let rows = statement.query_map([], |row| {
            Ok(TopicNav {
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
                owed: row.get::<_, u32>(8)? as usize,
                unread: row.get::<_, u32>(9)? as usize,
                waiting: row.get(10)?,
                only_yardd: row.get(11)?,
                open_alert: row.get(12)?,
                last_at: row.get(13)?,
                split_role: row.get(14)?,
                marked: row.get::<_, u32>(15)? as usize,
            })
        })?;
        for row in rows {
            visit(row?)?;
        }
        Ok(())
    }

    /// Only roots that can wait on the owner, not every subscribed topic.
    pub fn owner_needs_roots(&self, subscribed_only: bool) -> Result<Vec<i64>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT r.id FROM live_roots t CROSS JOIN posts r ON r.id = t.root
             WHERE NOT {settled} AND {owed} > 0
               AND (NOT ?1 OR EXISTS (SELECT 1 FROM subscriptions WHERE topic = r.id AND name = 'owner'))
             ORDER BY r.id", settled = is_settled(), owed = owed(),
        ))?;
        Ok(statement
            .query_map([subscribed_only], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// How many posts wait on the owner, over every topic: each open question
    /// counts, however many one topic holds.
    pub fn owner_owed_count(&self) -> Result<usize, StoreError> {
        let count: u32 = self.conn.query_row(
            &format!(
                "SELECT COALESCE(SUM({owed}), 0) FROM live_roots t CROSS JOIN posts r ON r.id = t.root
                 WHERE NOT {settled}",
                settled = is_settled(),
                owed = owed(),
            ),
            [],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }
}
