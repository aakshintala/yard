//! Sessions (`docs/design/roles.md`, section 10; ticket R15): a role's
//! memory of one subject, one harness conversation every activation on that
//! subject resumes; and the write log a session's prompts read from, whose
//! sequence number is the session's cursor, `shown_seq`.

use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;

use super::{Activation, Store, StoreError, Subject, SubjectKind};
use crate::session_age::TranscriptSize;
use crate::types::{TicketId, Timestamp};

/// One compaction as `yard activation restore` records it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Compaction {
    pub activation: i64,
    /// The context size in tokens before and after, from the hook's input.
    pub before: Option<u64>,
    pub after: Option<u64>,
    /// The harness's id for the compaction, when the hook's input leads to
    /// one.
    pub mark: Option<String>,
    /// The `writes` sequence number the restore read the store at.
    pub shown_seq: i64,
    /// The record of the brief's fixed part the restore's text carried
    /// (`Brief::fixed_record`): the session now holds that part, whatever
    /// it held before.
    pub fixed_hash: Option<String>,
}

/// A `sessions` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoleSession {
    pub id: i64,
    pub role: String,
    /// `ticket`, `topic`, `post`, `dm`, `due` or `improve`.
    pub kind: String,
    /// `ticket:<id>`, `topic:<root>`, `topic:<root>:owner` (the ordinary
    /// runs on a stand-up's topic), `post:<id>`, `dm:<role>` or
    /// `activation:<id>`: the key a journal line's `session_id` holds.
    pub key: String,
    /// The harness conversation's handle; None before the first activation
    /// and after a reset.
    pub job: Option<String>,
    /// The record of the stable part the session last saw: its hash, then
    /// each piece's (`Brief::fixed_record`), or a bare hash from before
    /// pieces were recorded.
    pub fixed_hash: Option<String>,
    /// The write sequence number its last prompt read the store at.
    pub shown_seq: Option<i64>,
    /// The newest ticket event seq when its last prompt was built: events
    /// after it are new to the session. None before it was kept.
    pub shown_event: Option<i64>,
    pub last_ended_at: Option<Timestamp>,
    pub compactions: i64,
    pub reset_at: Option<Timestamp>,
    pub reset_by: Option<String>,
    pub reset_why: Option<String>,
    pub created_at: Timestamp,
}

/// A lane's session (kind `lane`) has no role: it reads as `""`.
const COLUMNS: &str = "id, COALESCE(role, ''), kind, key, job, fixed_hash, shown_seq, last_ended_at, \
     compactions, reset_at, reset_by, reset_why, created_at, shown_event";

fn row_session(row: &Row<'_>) -> rusqlite::Result<RoleSession> {
    let at = |index: usize| -> rusqlite::Result<Option<Timestamp>> {
        Ok(row.get::<_, Option<i64>>(index)?.map(Timestamp))
    };
    Ok(RoleSession {
        id: row.get(0)?,
        role: row.get(1)?,
        kind: row.get(2)?,
        key: row.get(3)?,
        job: row.get(4)?,
        fixed_hash: row.get(5)?,
        shown_seq: row.get(6)?,
        last_ended_at: at(7)?,
        compactions: row.get(8)?,
        reset_at: at(9)?,
        reset_by: row.get(10)?,
        reset_why: row.get(11)?,
        created_at: Timestamp(row.get(12)?),
        shown_event: row.get(13)?,
    })
}

/// What kind of write a headline reports (section 10, Headlines).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteKind {
    Decision,
    Journal,
    Commitment,
    Lesson,
    /// A topic opened: a root post that is not a decision.
    Topic,
}

/// One write of a role, as a headline shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Write {
    pub seq: i64,
    pub kind: WriteKind,
    /// `P-<id>`, `D-<ticket>-<n>`, `J-<id>`, `C-<id>` or `L-<id>`.
    pub name: String,
    /// What happened: `decision`, `journal line`, `topic opened`,
    /// `commitment added`, `done` or `dropped`, `lesson added`, `replaces
    /// L-<id>` or `retired`.
    pub what: String,
    pub ticket: Option<TicketId>,
    /// The topic it was written in, or opened.
    pub topic: Option<i64>,
    /// The ticket's repo, or a `repo` decision's.
    pub repo: Option<String>,
    pub activation: Option<i64>,
    pub session_id: Option<i64>,
    pub at: Timestamp,
    pub text: String,
}

/// A decision recorded after a session's cursor that corrects one of the
/// session's own: it replaces a decision the session recorded, or replies
/// to one of its posts (section 10, Boundaries).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Correction {
    pub post: i64,
    /// The session's post it corrects.
    pub corrects: i64,
    pub sender: String,
    pub at: Timestamp,
    pub body: String,
}

/// The kind and key of the session a subject gets by the table of section
/// 10, and the other key the same subject may already have: a post and the
/// topic it opened are one subject. `activation` is the activation's own
/// id, the key of a subject that is its own session.
fn session_key(
    subject: Subject,
    ticket: Option<TicketId>,
    activation: i64,
) -> (&'static str, String, Option<String>) {
    match (ticket, subject.kind, subject.id) {
        (Some(ticket), _, _) => ("ticket", format!("ticket:{}", ticket.0), None),
        (None, SubjectKind::Topic, Some(id)) => {
            ("topic", format!("topic:{id}"), Some(format!("post:{id}")))
        }
        (None, SubjectKind::Post, Some(id)) => {
            ("post", format!("post:{id}"), Some(format!("topic:{id}")))
        }
        (None, SubjectKind::Alerts, _) => ("alerts", format!("activation:{activation}"), None),
        (None, SubjectKind::Improve, _) => ("improve", format!("activation:{activation}"), None),
        _ => ("due", format!("activation:{activation}"), None),
    }
}

/// The SQL that reads the writes a headline reports, with each one's
/// ticket, topic, repo and text: decisions (posts and rows), journal lines,
/// commitments added, done or dropped, lessons added, replaced or retired,
/// and topics opened. A reply that is not a decision is no headline.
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
      AND (w.kind != 'post'
           OR w.post_kind = 'decision'
           OR (w.reply_to IS NULL
               AND w.post_kind IN ('question', 'post', 'alert')))
      AND NOT (w.kind = 'lesson' AND w.op = 'retired'
               AND EXISTS (SELECT 1 FROM lessons WHERE replaces = w.ref))";

fn row_write(row: &Row<'_>) -> rusqlite::Result<Write> {
    let kind: String = row.get(1)?;
    let id: i64 = row.get(2)?;
    let op: String = row.get(3)?;
    let post_kind: Option<String> = row.get(7)?;
    let ticket: Option<i64> = row.get(9)?;
    let decision_n: Option<i64> = row.get(12)?;
    let replaces: Option<i64> = row.get(13)?;
    let (kind, name, what) = match kind.as_str() {
        "post" if post_kind.as_deref() == Some("decision") => (
            WriteKind::Decision,
            format!("P-{id}"),
            "decision".to_string(),
        ),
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
    })
}

impl Store {
    /// [`session_key`] for `role`, with its standing topic with the owner
    /// its one `dm` session (roles.md section 10). On a stand-up's topic a
    /// run that is no stand-up `turn` has a session of its own, so the
    /// role's turn never waits for it (D-1511-1).
    fn session_key_of(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
        turn: bool,
        activation: i64,
    ) -> Result<(&'static str, String, Option<String>), StoreError> {
        if ticket.is_none()
            && matches!(subject.kind, SubjectKind::Topic | SubjectKind::Post)
            && let Some(id) = subject.id
            && self.standing_role(id)?.as_deref() == Some(role)
        {
            return Ok(("dm", format!("dm:{role}"), None));
        }
        if !turn
            && ticket.is_none()
            && let Some(root) = self.standup_root_of(subject)?
        {
            return Ok(("topic", format!("topic:{root}:owner"), None));
        }
        Ok(session_key(subject, ticket, activation))
    }

    /// Give activation `id` of `role` its session by the table of section
    /// 10, adding the session when the subject has none yet. `turn` is
    /// whether it is a stand-up's. For the caller's transaction.
    pub(super) fn assign_session(
        &self,
        id: i64,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
        turn: bool,
    ) -> Result<i64, StoreError> {
        let (kind, key, other) = self.session_key_of(role, subject, ticket, turn, id)?;
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM sessions WHERE role = ?1 AND key IN (?2, ?3) ORDER BY id LIMIT 1",
                params![role, key, other],
                |row| row.get(0),
            )
            .optional()?;
        let session = match found {
            Some(session) => session,
            None => self.conn.query_row(
                "INSERT INTO sessions (role, kind, key, created_at) VALUES (?1, ?2, ?3, ?4)
                 RETURNING id",
                params![role, kind, key, self.now().0],
                |row| row.get(0),
            )?,
        };
        self.conn.execute(
            "UPDATE activations SET session_id = ?2 WHERE id = ?1",
            params![id, session],
        )?;
        Ok(session)
    }

    /// The session `role`'s activations on `subject` share, if it has one
    /// already: none for a subject that is its own session. `turn` picks
    /// between a stand-up topic's two: its turns' or its ordinary runs'.
    /// Reads only.
    pub fn find_session(
        &self,
        role: &str,
        subject: Subject,
        ticket: Option<TicketId>,
        turn: bool,
    ) -> Result<Option<RoleSession>, StoreError> {
        let (kind, key, other) = self.session_key_of(role, subject, ticket, turn, 0)?;
        if matches!(kind, "due" | "improve" | "alerts") {
            return Ok(None);
        }
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM sessions WHERE role = ?1 AND key IN (?2, ?3)
                     ORDER BY id LIMIT 1"
                ),
                params![role, key, other],
                row_session,
            )
            .optional()?)
    }

    pub fn role_session(&self, id: i64) -> Result<RoleSession, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM sessions WHERE id = ?1"),
                [id],
                row_session,
            )
            .optional()?
            .ok_or(StoreError::NoSession(id))
    }

    /// Sessions, of `role` when given, the most recently active first.
    pub fn role_sessions(&self, role: Option<&str>) -> Result<Vec<RoleSession>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM sessions AS s WHERE ?1 IS NULL OR role = ?1
             ORDER BY (SELECT MAX(id) FROM activations WHERE session_id = s.id) DESC, id DESC"
        ))?;
        let rows = statement.query_map(params![role], row_session)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The activations of session `id`, oldest first.
    pub fn session_activations(&self, id: i64) -> Result<Vec<Activation>, StoreError> {
        let mut ids: Vec<i64> = {
            let mut statement = self
                .conn
                .prepare("SELECT id FROM activations WHERE session_id = ?1 ORDER BY id")?;
            let rows = statement.query_map([id], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        ids.dedup();
        ids.into_iter().map(|id| self.activation(id)).collect()
    }

    /// The store's write sequence number now: what a prompt built from here
    /// on reads the store at.
    pub fn write_seq(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM writes", [], |row| {
                row.get(0)
            })?)
    }

    /// The newest ticket event's seq now, 0 with none: a prompt built from
    /// here on has shown every event up to it. Events keep their own
    /// sequence, apart from `writes`.
    pub fn event_seq(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |row| {
                row.get(0)
            })?)
    }

    /// The write sequence number the store stood at, at `at`: the cursor of
    /// a session that ran before cursors were kept.
    pub fn write_seq_at(&self, at: Timestamp) -> Result<i64, StoreError> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM writes WHERE at <= ?1",
            [at.0],
            |row| row.get(0),
        )?)
    }

    /// Whether an earlier activation of `session` ran on `subject`: its
    /// prompt carried the subject already.
    pub fn session_had_subject(
        &self,
        session: i64,
        subject: crate::store::Subject,
    ) -> Result<bool, StoreError> {
        let text = subject.to_string();
        let (kind, id) = match text.split_once(':') {
            Some((kind, id)) => (kind.to_string(), Some(id.to_string())),
            None => (text, None),
        };
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM activations
             WHERE session_id = ?1 AND state = 'ended' AND started_at IS NOT NULL
               AND subject_kind = ?2 AND subject_id IS ?3)",
            params![session, kind, id],
            |row| row.get(0),
        )?)
    }

    /// Remember the revisions actually rendered in a prompt, not command reads.
    /// A fresh harness conversation discards the previous one's deliveries.
    pub fn record_post_deliveries(
        &self,
        session: i64,
        posts: &[(i64, i64)],
        fresh: bool,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            if fresh {
                self.conn
                    .execute("DELETE FROM session_posts WHERE session = ?1", [session])?;
            }
            for &(post, revision) in posts {
                self.conn.execute(
                    "INSERT INTO session_posts (session, post, revision) VALUES (?1, ?2, ?3)
                     ON CONFLICT(session, post) DO UPDATE
                     SET revision = MAX(revision, excluded.revision), given_in = NULL, unread = 0",
                    params![session, post, revision],
                )?;
            }
            Ok(())
        })
    }

    /// Note that activation `activation` gives `posts` to `session` as the
    /// owner's own messages. For [`Store::end_owner_messages`], once
    /// [`Store::record_post_deliveries`] has recorded them.
    pub fn record_owner_messages(
        &self,
        session: i64,
        activation: i64,
        posts: &[i64],
    ) -> Result<(), StoreError> {
        for post in posts {
            self.conn.execute(
                "UPDATE session_posts SET given_in = ?3 WHERE session = ?1 AND post = ?2",
                params![session, post, activation],
            )?;
        }
        Ok(())
    }

    /// Mark the owner's messages the ended `activation`'s session did not
    /// take: the newest `unread`, or every one when that is None.
    pub(super) fn end_owner_messages(
        &self,
        activation: i64,
        unread: Option<u32>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE session_posts SET unread = 1 WHERE rowid IN (
                 SELECT rowid FROM session_posts WHERE given_in = ?1
                 ORDER BY post DESC LIMIT ?2)",
            params![activation, unread.map_or(-1, i64::from)],
        )?;
        Ok(())
    }

    /// Record the posts activation `activation` of `session` was sent while it
    /// ran, each at the revision it was sent: its conversation holds them. An
    /// older send kept no revision and counts as the first. A post of the
    /// owner's that was `held` for a further turn is unread when the run did
    /// not end cleanly, since `held` is answered before that turn.
    pub fn record_sent_posts(&self, session: i64, activation: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO session_posts (session, post, revision, unread)
             SELECT ?1, p.id, COALESCE(s.revision, 1),
                    s.state = 'held' AND p.sender = 'owner'
                        AND a.end_reason NOT IN ('settled', 'waiting', 'unsettled')
             FROM sends s JOIN posts p ON s.item = 'P-' || p.id
             JOIN activations a ON a.id = s.activation
             WHERE s.activation = ?2 AND s.state IN ('sent', 'held')
             ON CONFLICT(session, post) DO UPDATE
             SET revision = MAX(revision, excluded.revision), unread = 0
             WHERE excluded.unread = 0",
            [session, activation],
        )?;
        Ok(())
    }

    /// The posts the conversation of `session` was given.
    pub fn posts_given(&self, session: i64) -> Result<std::collections::BTreeSet<i64>, StoreError> {
        self.session_posts(session, false)
    }

    /// The owner's posts `session` was given and did not take.
    pub fn posts_unread(
        &self,
        session: i64,
    ) -> Result<std::collections::BTreeSet<i64>, StoreError> {
        self.session_posts(session, true)
    }

    fn session_posts(
        &self,
        session: i64,
        unread: bool,
    ) -> Result<std::collections::BTreeSet<i64>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT post FROM session_posts WHERE session = ?1 AND unread = ?2")?;
        let rows = statement.query_map(params![session, unread], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether any session of `role` was given post `post`, in a prompt or
    /// while it ran.
    pub fn post_given_to_role(&self, role: &str, post: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_posts p JOIN sessions s ON s.id = p.session
                           WHERE p.post = ?2 AND s.role = ?1 AND p.unread = 0)
                 OR EXISTS(SELECT 1 FROM sends d JOIN activations a ON a.id = d.activation
                           WHERE d.item = 'P-' || ?2 AND a.role = ?1
                             AND d.state IN ('sent', 'held'))",
            params![role, post],
            |row| row.get(0),
        )?)
    }

    /// Latest text of each delivered post edited since that delivery.
    /// Multiple edits coalesce; merely reading this list acknowledges nothing.
    pub fn edited_session_posts(&self, session: i64) -> Result<Vec<super::Post>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT p.id FROM posts p JOIN session_posts s ON s.post = p.id
             WHERE s.session = ?1 AND s.unread = 0 AND p.revision > s.revision
             ORDER BY p.id",
        )?;
        let ids = statement.query_map([session], |row| row.get::<_, i64>(0))?;
        ids.map(|id| self.post(id?)).collect()
    }

    /// Record a prompt the session was given: the sequence number it read
    /// the store at, the newest event it read, the stable part it carried or the session already had,
    /// and the harness conversation it went to.
    pub fn record_prompt(
        &self,
        session: i64,
        shown_seq: i64,
        shown_event: Option<i64>,
        fixed_hash: &str,
        job: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE sessions SET shown_seq = ?2, shown_event = ?3, fixed_hash = ?4, job = ?5
             WHERE id = ?1",
            params![session, shown_seq, shown_event, fixed_hash, job],
        )?;
        Ok(())
    }

    /// Record a compaction `yard activation restore` put state back after
    /// (section 10): a row of `compactions`, one more on
    /// `sessions.compactions`, and the session's cursor moved to
    /// `shown_seq`, the sequence number the restore read the store at.
    /// `mark` is the harness's id for the compaction, or one unique to it:
    /// a second record of one marked compaction adds nothing. Without a
    /// mark no row is added, never one with an empty or NULL mark (SQLite's
    /// `UNIQUE` lets any number of NULLs in, and one empty mark would stand
    /// for every compaction that had none): the compaction stays one more
    /// than was recorded, so the activation shows as compacted without its
    /// state put back (D-207-4). The cursor moves either way, as the text
    /// was printed. True when it added the row.
    pub fn record_compaction(&self, compaction: &Compaction) -> Result<bool, StoreError> {
        let tx = self.join()?;
        let row = self.activation(compaction.activation)?;
        let added = match compaction.mark.as_deref() {
            Some(mark) => {
                self.conn.execute(
                    "INSERT OR IGNORE INTO compactions
                         (session_id, activation, at, tokens_before, tokens_after, mark)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        row.session_id,
                        compaction.activation,
                        self.now().0,
                        compaction.before.map(|n| n as i64),
                        compaction.after.map(|n| n as i64),
                        mark,
                    ],
                )? == 1
            }
            None => false,
        };
        if let Some(session) = row.session_id {
            if added {
                self.conn.execute(
                    "UPDATE sessions SET compactions = compactions + 1 WHERE id = ?1",
                    [session],
                )?;
            }
            self.conn.execute(
                "UPDATE sessions SET shown_seq = MAX(COALESCE(shown_seq, 0), ?2),
                     fixed_hash = COALESCE(?3, fixed_hash)
                 WHERE id = ?1",
                params![session, compaction.shown_seq, compaction.fixed_hash],
            )?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(added)
    }

    /// How many compactions `restore` recorded in activation `id`.
    pub fn compactions_recorded(&self, id: i64) -> Result<u64, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM compactions WHERE activation = ?1",
            [id],
            |row| row.get(0),
        )?;
        Ok(count as u64)
    }

    /// Mark the session of an activation that ended: the time of its last
    /// turn and its transcript size after `run`, for the session-age rule.
    pub(super) fn session_ended(
        &self,
        session: Option<i64>,
        at: Timestamp,
        run: Option<TranscriptSize>,
        resumed: bool,
    ) -> Result<(), StoreError> {
        if let Some(session) = session {
            self.session_turn_ended(session, at, run, resumed)?;
        }
        Ok(())
    }

    /// Record that a turn of session `id` ended at `at`, its run's size
    /// `run`: a resumed run's size goes on from the session's
    /// ([`TranscriptSize::after_resume`]); a new conversation's is its own.
    pub fn session_turn_ended(
        &self,
        id: i64,
        at: Timestamp,
        run: Option<TranscriptSize>,
        resumed: bool,
    ) -> Result<(), StoreError> {
        let size = match resumed {
            true => TranscriptSize::after_resume(self.session_transcript(id)?, run),
            false => run,
        };
        self.conn.execute(
            "UPDATE sessions SET last_ended_at = ?2, transcript_tokens = ?3,
                 transcript_estimated = ?4
             WHERE id = ?1",
            params![
                id,
                at.0,
                size.map(|size| size.tokens as i64),
                size.map(|size| size.estimated)
            ],
        )?;
        Ok(())
    }

    /// Session `id`'s transcript size as its last turn left it; `None` when
    /// not known.
    pub fn session_transcript(&self, id: i64) -> Result<Option<TranscriptSize>, StoreError> {
        let (tokens, estimated): (Option<i64>, Option<bool>) = self
            .conn
            .query_row(
                "SELECT transcript_tokens, transcript_estimated FROM sessions WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .unwrap_or((None, None));
        Ok(tokens.map(|tokens| TranscriptSize {
            tokens: tokens.max(0) as u64,
            estimated: estimated.unwrap_or(true),
        }))
    }

    /// `yard session reset`: the session's next activation starts a new
    /// conversation from a full brief. Its cursor and record stay.
    pub fn reset_session(&self, id: i64, by: &str, why: &str) -> Result<RoleSession, StoreError> {
        if why.trim().is_empty() {
            return Err(StoreError::Activation("--why is blank".to_string()));
        }
        let session = self.role_session(id)?;
        // A lane's session is no role's: any role may reset it
        // (`docs/design/pipeline.md`, section 4).
        if !matches!(by, super::OWNER | "admin") && by != session.role && session.kind != "lane" {
            return Err(StoreError::Activation(format!(
                "S-{id} is {}'s session: only that role or the owner resets it",
                session.role
            )));
        }
        self.conn.execute(
            "UPDATE sessions SET job = NULL, reset_at = ?2, reset_by = ?3, reset_why = ?4
             WHERE id = ?1",
            params![id, self.now().0, by, why],
        )?;
        self.role_session(id)
    }

    /// Every write activation `id` made, oldest first, each as what it was
    /// and its id: `post P-4`, `decision D-2-1`, `commitment done C-3`; then
    /// the tickets it filed, the misses it marked and its actions on
    /// tickets, which `writes` does not hold.
    pub fn activation_writes(&self, id: i64) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT w.kind, w.ref, w.op, d.ticket_id, d.n FROM writes AS w
             LEFT JOIN decisions AS d ON w.kind = 'decision' AND d.id = w.ref
             WHERE w.activation = ?1 ORDER BY w.seq",
        )?;
        let rows = statement.query_map([id], |row| {
            let kind: String = row.get(0)?;
            let id: i64 = row.get(1)?;
            let op: String = row.get(2)?;
            let ticket: Option<i64> = row.get(3)?;
            let n: Option<i64> = row.get(4)?;
            Ok(match (kind.as_str(), op.as_str()) {
                ("post", _) => format!("post P-{id}"),
                ("decision", _) => format!(
                    "decision D-{}-{}",
                    ticket.unwrap_or_default(),
                    n.unwrap_or_default()
                ),
                ("journal", _) => format!("journal line J-{id}"),
                ("commitment", "new") => format!("commitment added C-{id}"),
                ("commitment", op) => format!("commitment {op} C-{id}"),
                ("lesson", "new") => format!("lesson added L-{id}"),
                (_, op) => format!("{kind} {op} L-{id}"),
            })
        })?;
        let mut writes: Vec<String> = rows.collect::<Result<_, _>>()?;
        // A ticket it filed is a write too, though no trigger of `writes`
        // covers it.
        let mut statement = self
            .conn
            .prepare("SELECT id FROM tickets WHERE activation = ?1 ORDER BY id")?;
        let filed = statement.query_map([id], |row| row.get::<_, i64>(0))?;
        for ticket in filed {
            writes.push(format!("ticket filed {}", TicketId(ticket?)));
        }
        // So is a miss it marked: `misses` is no table of `writes` either.
        let mut statement = self
            .conn
            .prepare("SELECT id FROM misses WHERE activation = ?1 ORDER BY id")?;
        let marked = statement.query_map([id], |row| row.get::<_, i64>(0))?;
        for miss in marked {
            writes.push(format!("miss marked M-{}", miss?));
        }
        // So is each action on a ticket: a priority, an edit, an unpark, a
        // close request, a label.
        let mut statement = self.conn.prepare(
            "SELECT ticket_id, action FROM ticket_actions WHERE activation = ?1 ORDER BY seq",
        )?;
        let acted = statement.query_map([id], |row| {
            Ok((TicketId(row.get(0)?), row.get::<_, String>(1)?))
        })?;
        for action in acted {
            let (ticket, action) = action?;
            writes.push(format!("ticket {ticket} {action}"));
        }
        Ok(writes)
    }

    /// Note `action` on `ticket` for the activation whose token made it, so
    /// the alert of a compacted activation lists it. Nothing without one.
    pub(super) fn note_ticket_action(
        &self,
        ticket: TicketId,
        action: &str,
    ) -> Result<(), StoreError> {
        if let Some((activation, _)) = &self.activation {
            self.conn.execute(
                "INSERT INTO ticket_actions (ticket_id, action, activation, at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![ticket.0, action, activation, self.now().0],
            )?;
        }
        Ok(())
    }

    /// The writes of `role`'s activations a headline reports, newest first:
    /// those after `after` when given, of sessions other than `session`
    /// when given.
    pub fn role_writes(
        &self,
        role: &str,
        session: Option<i64>,
        after: Option<i64>,
    ) -> Result<Vec<Write>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "{WRITES} AND (?2 IS NULL OR w.session_id IS NOT ?2) AND w.seq > COALESCE(?3, 0)
             ORDER BY w.seq DESC"
        ))?;
        let rows = statement.query_map(params![role, session, after], row_write)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// `yard read --by <role> --since <time>`: every write of `role` a
    /// headline reports, at or after `since`, newest first. Journal lines
    /// are held to the caller's reach: a role reads only its own.
    pub fn role_writes_since(
        &self,
        role: &str,
        since: Timestamp,
    ) -> Result<Vec<Write>, StoreError> {
        let mut statement = self
            .conn
            .prepare(&format!("{WRITES} AND w.at >= ?2 ORDER BY w.seq DESC"))?;
        let rows = statement.query_map(params![role, since.0], row_write)?;
        let writes: Vec<Write> = rows.collect::<Result<_, _>>()?;
        let reader = self
            .caller
            .as_deref()
            .filter(|name| !matches!(*name, super::OWNER | "admin"));
        Ok(writes
            .into_iter()
            .filter(|write| {
                write.kind != WriteKind::Journal || reader.is_none_or(|reader| reader == role)
            })
            .collect())
    }

    /// Each (`kind`, `ref`) written after `after`: a post, a decision row,
    /// a lesson and the rest, by table name.
    pub fn written_after(&self, after: i64) -> Result<Vec<(String, i64, String)>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT kind, ref, op FROM writes WHERE seq > ?1 ORDER BY seq")?;
        let rows =
            statement.query_map([after], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The decisions recorded after `after` that correct session
    /// `session`'s own: a decision post that replaces one of its posts or
    /// replies to one, written by any other session or writer.
    pub fn corrections(&self, session: i64, after: i64) -> Result<Vec<Correction>, StoreError> {
        // `own`: the posts the session's activations wrote.
        let mut statement = self.conn.prepare(
            "WITH own AS (SELECT p.id FROM posts AS p
                          JOIN activations AS a ON a.id = p.activation
                          WHERE a.session_id = ?1)
             SELECT p.id, CASE WHEN p.replaces IN (SELECT id FROM own) THEN p.replaces
                               ELSE p.reply_to END,
                    p.sender, p.at, p.body
             FROM writes AS w JOIN posts AS p ON w.kind = 'post' AND p.id = w.ref
             WHERE w.seq > ?2 AND p.kind = 'decision'
               AND (p.replaces IN (SELECT id FROM own) OR p.reply_to IN (SELECT id FROM own))
               AND (p.activation IS NULL
                    OR p.activation NOT IN (SELECT id FROM activations WHERE session_id = ?1))
             ORDER BY w.seq",
        )?;
        let rows = statement.query_map(params![session, after], |row| {
            Ok(Correction {
                post: row.get(0)?,
                corrects: row.get(1)?,
                sender: row.get(2)?,
                at: Timestamp(row.get(3)?),
                body: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
