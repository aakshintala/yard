//! The writes and ticket actions of a role's activations as headlines and
//! `yard read --by` list them (`docs/design/roles.md`, section 10,
//! Headlines).
//!
//! Holds: The queries for one role's writes and actions.
//!
//! Edit it for: What a headline or `yard read --by` reports.

use rusqlite::{Row, params};
use serde::Serialize;

use super::merge_holds::{MERGE_HOLD_CLEARED, MERGE_HOLD_SET, TICKET_MERGE_HOLD};
use super::{Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// What kind of write a headline reports (section 10, Headlines).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WriteKind {
    Decision,
    Journal,
    Commitment,
    Lesson,
    /// A topic opened: a root post that is not a decision.
    Topic,
    /// A reply that is not a decision.
    Reply,
    /// A ticket action that changes what happens next.
    Action,
}

/// One write of a role, as a headline shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Write {
    /// The `writes` sequence number; for an action, its sequence among
    /// ticket actions, which is apart from it.
    pub(crate) seq: i64,
    pub(crate) kind: WriteKind,
    /// `P-<id>`, `D-<ticket>-<n>`, `J-<id>`, `C-<id>` or `L-<id>`; for an
    /// action, the action as noted: its event's name, or the edge it made.
    pub(crate) name: String,
    /// What happened: `decision`, `journal line`, `topic opened`, `reply`,
    /// `commitment added`, `done` or `dropped`, `lesson added`, `replaces
    /// L-<id>` or `retired`; for an action, its name in words.
    pub(crate) what: String,
    pub(crate) ticket: Option<TicketId>,
    /// The topic it was written in, or opened.
    pub(crate) topic: Option<i64>,
    /// The ticket's repo, or a `repo` decision's.
    pub(crate) repo: Option<String>,
    pub(crate) activation: Option<i64>,
    pub(crate) session_id: Option<i64>,
    pub(crate) at: Timestamp,
    /// Empty for an action.
    pub(crate) text: String,
    /// The seq of the ticket event an action is. `None` for any other write,
    /// an action that is no event, and one noted before this was kept.
    #[serde(skip)]
    pub(crate) event: Option<i64>,
}

/// The SQL that reads the writes a role made, with each one's ticket, topic,
/// repo and text: posts, decision rows, journal lines, commitments added,
/// done or dropped, and lessons added, replaced or retired. A caller adds
/// which of the posts it takes.
const WRITES: &str = "
    WITH w AS (
        SELECT w.seq, w.kind, w.ref, w.op, w.activation, a.session_id, a.role, w.at,
               p.kind AS post_kind, p.reply_to, p.topic AS post_topic, p.repo AS post_repo,
               d.n AS decision_n, l.replaces AS lesson_replaces,
               CASE w.kind WHEN 'post' THEN p.ticket WHEN 'decision' THEN d.ticket_id
                           WHEN 'journal' THEN j.ticket WHEN 'commitment' THEN c.ticket END
                   AS ticket,
               CASE w.kind WHEN 'post' THEN COALESCE(p.topic, p.id)
                           WHEN 'decision' THEN d.topic WHEN 'journal' THEN j.topic END
                   AS topic,
               CASE w.kind WHEN 'post' THEN p.body WHEN 'decision' THEN d.text
                           WHEN 'journal' THEN j.text WHEN 'commitment' THEN c.text
                           WHEN 'lesson' THEN l.text END
                   AS text
        FROM writes AS w
        JOIN activations AS a ON a.id = w.activation
        LEFT JOIN posts AS p ON w.kind = 'post' AND p.id = w.ref
        LEFT JOIN decisions AS d ON w.kind = 'decision' AND d.id = w.ref
        LEFT JOIN journal AS j ON w.kind = 'journal' AND j.id = w.ref
        LEFT JOIN commitments AS c ON w.kind = 'commitment' AND c.id = w.ref
        LEFT JOIN lessons AS l ON w.kind = 'lesson' AND l.id = w.ref
    )
    SELECT w.seq, w.kind, w.ref, w.op, w.activation, w.session_id, w.at, w.post_kind,
           w.reply_to, w.ticket, w.topic, COALESCE(t.repo, w.post_repo), w.decision_n,
           w.lesson_replaces, COALESCE(w.text, '')
    FROM w LEFT JOIN tickets AS t ON t.id = w.ticket
    WHERE w.role = ?1
      AND NOT (w.kind = 'lesson' AND w.op = 'retired'
               AND EXISTS (SELECT 1 FROM lessons WHERE replaces = w.ref))";

/// A decision, or a post that opens a topic: no reply.
const NO_REPLIES: &str = "(w.kind != 'post'
    OR w.post_kind = 'decision'
    OR (w.reply_to IS NULL AND w.post_kind IN ('question', 'post', 'alert')))";

/// [`NO_REPLIES`], and the replies too.
const AND_REPLIES: &str = "(w.kind != 'post'
    OR w.post_kind = 'decision'
    OR (w.reply_to IS NULL AND w.post_kind IN ('question', 'post', 'alert'))
    OR (w.reply_to IS NOT NULL AND w.post_kind IN ('question', 'answer', 'post', 'alert')))";

/// The ticket actions that change what happens next (section 10,
/// Headlines): not a label, a milestone or a note. `ticket.merge_hold` is how
/// a merge hold and its release were both noted before t-1472.
const ACTIONS: &str = "
    SELECT ta.seq, ta.ticket_id, ta.action, ta.activation, a.session_id, ta.at, t.repo,
           ta.event
    FROM ticket_actions AS ta
    JOIN activations AS a ON a.id = ta.activation
    JOIN tickets AS t ON t.id = ta.ticket_id
    WHERE a.role = ?1
      AND (ta.action IN ('question.answered', 'questions.answered', 'findings.settled',
                         'unparked', 'park.moved', 'ticket.placed', 'hold set',
                         'hold cleared', 'merge hold set', 'merge hold cleared',
                         'ticket.merge_hold', 'ticket.edited', 'ticket.body_changed',
                         'ticket.split', 'second_review.approved', 'close.requested',
                         'ticket.closed')
           OR ta.action LIKE 'blocked by %' OR ta.action LIKE 'unblocked from %')
      AND (?2 IS NULL OR a.session_id IS NOT ?2)
      AND (?3 IS NULL OR ta.ticket_id = ?3)
      AND (?4 IS NULL OR ta.seq > ?4)
      AND (?5 IS NULL OR ta.at >= ?5)
    ORDER BY ta.seq DESC";

fn row_write(row: &Row<'_>) -> rusqlite::Result<Write> {
    let kind: String = row.get(1)?;
    let id: i64 = row.get(2)?;
    let op: String = row.get(3)?;
    let post_kind: Option<String> = row.get(7)?;
    let reply_to: Option<i64> = row.get(8)?;
    let ticket: Option<i64> = row.get(9)?;
    let decision_n: Option<i64> = row.get(12)?;
    let replaces: Option<i64> = row.get(13)?;
    let (kind, name, what) = match kind.as_str() {
        "post" if post_kind.as_deref() == Some("decision") => (
            WriteKind::Decision,
            format!("P-{id}"),
            "decision".to_string(),
        ),
        "post" if reply_to.is_some() => (WriteKind::Reply, format!("P-{id}"), "reply".to_string()),
        "post" => (
            WriteKind::Topic,
            format!("P-{id}"),
            "topic opened".to_string(),
        ),
        "decision" => (
            WriteKind::Decision,
            format!(
                "D-{}-{}",
                ticket.unwrap_or_default(),
                decision_n.unwrap_or_default()
            ),
            "decision".to_string(),
        ),
        "journal" => (
            WriteKind::Journal,
            format!("J-{id}"),
            "journal line".to_string(),
        ),
        "commitment" => (
            WriteKind::Commitment,
            format!("C-{id}"),
            match op.as_str() {
                "new" => "commitment added".to_string(),
                op => format!("commitment {op}"),
            },
        ),
        _ => (
            WriteKind::Lesson,
            format!("L-{id}"),
            match (op.as_str(), replaces) {
                ("retired", _) => "lesson retired".to_string(),
                (_, Some(old)) => format!("lesson replaces L-{old}"),
                _ => "lesson added".to_string(),
            },
        ),
    };
    Ok(Write {
        seq: row.get(0)?,
        kind,
        name,
        what,
        ticket: ticket.map(TicketId),
        topic: row.get(10)?,
        repo: row.get(11)?,
        activation: row.get(4)?,
        session_id: row.get(5)?,
        at: Timestamp(row.get(6)?),
        text: row.get(14)?,
        event: None,
    })
}

fn row_action(row: &Row<'_>) -> rusqlite::Result<Write> {
    let action: String = row.get(2)?;
    let (name, what) = match action.as_str() {
        // Named as its event, so a prompt that lists the event is matched.
        MERGE_HOLD_SET | MERGE_HOLD_CLEARED => (TICKET_MERGE_HOLD.to_string(), action),
        TICKET_MERGE_HOLD => (action, "merge hold set or cleared".to_string()),
        _ => (action.clone(), action.replace(['.', '_'], " ")),
    };
    Ok(Write {
        seq: row.get(0)?,
        kind: WriteKind::Action,
        what,
        name,
        ticket: Some(TicketId(row.get(1)?)),
        topic: None,
        repo: row.get(6)?,
        activation: row.get(3)?,
        session_id: row.get(4)?,
        at: Timestamp(row.get(5)?),
        text: String::new(),
        event: row.get(7)?,
    })
}

impl Store {
    /// The writes of `role`'s activations a headline reports for a subject
    /// with no ticket and no topic, newest first: those after `after` when
    /// given, of sessions other than `session` when given. No replies and no
    /// actions.
    pub(crate) fn role_writes(
        &self,
        role: &str,
        session: Option<i64>,
        after: Option<i64>,
    ) -> Result<Vec<Write>, StoreError> {
        self.writes_of(role, session, after, NO_REPLIES)
    }

    /// The decisions, topics opened and replies of `role`'s activations,
    /// newest first: those after `after` when given, of sessions other than
    /// `session` when given.
    pub(crate) fn role_posts(
        &self,
        role: &str,
        session: Option<i64>,
        after: Option<i64>,
    ) -> Result<Vec<Write>, StoreError> {
        let mut writes = self.writes_of(role, session, after, AND_REPLIES)?;
        writes.retain(|write| {
            matches!(
                write.kind,
                WriteKind::Decision | WriteKind::Topic | WriteKind::Reply
            )
        });
        Ok(writes)
    }

    fn writes_of(
        &self,
        role: &str,
        session: Option<i64>,
        after: Option<i64>,
        posts: &str,
    ) -> Result<Vec<Write>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "{WRITES} AND {posts} AND (?2 IS NULL OR w.session_id IS NOT ?2)
             AND w.seq > COALESCE(?3, 0) ORDER BY w.seq DESC"
        ))?;
        let rows = statement.query_map(params![role, session, after], row_write)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The ticket actions of `role`'s activations a headline reports, newest
    /// first: of sessions other than `session`, on `ticket`, after the
    /// action `after` and at or after `since`, each when given.
    pub(crate) fn role_actions(
        &self,
        role: &str,
        session: Option<i64>,
        ticket: Option<TicketId>,
        after: Option<i64>,
        since: Option<Timestamp>,
    ) -> Result<Vec<Write>, StoreError> {
        let mut statement = self.conn.prepare(ACTIONS)?;
        let rows = statement.query_map(
            params![
                role,
                session,
                ticket.map(|ticket| ticket.0),
                after,
                since.map(|since| since.0)
            ],
            row_action,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `yard read --by <role> --since <time>`: every write and ticket action
    /// of `role` a headline may report, at or after `since`, newest first.
    /// Journal lines are held to the caller's reach: a role reads only its
    /// own.
    pub(crate) fn role_writes_since(
        &self,
        role: &str,
        since: Timestamp,
    ) -> Result<Vec<Write>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "{WRITES} AND {AND_REPLIES} AND w.at >= ?2 ORDER BY w.seq DESC"
        ))?;
        let rows = statement.query_map(params![role, since.0], row_write)?;
        let mut writes: Vec<Write> = rows.collect::<Result<_, _>>()?;
        let reader = self
            .caller
            .as_deref()
            .filter(|name| !matches!(*name, super::OWNER | "admin"));
        writes.retain(|write| {
            write.kind != WriteKind::Journal || reader.is_none_or(|reader| reader == role)
        });
        writes.extend(self.role_actions(role, None, None, None, Some(since))?);
        // Newest first: a stable sort keeps each list's own order within
        // one instant.
        writes.sort_by_key(|write| std::cmp::Reverse(write.at));
        Ok(writes)
    }
}
