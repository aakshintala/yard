//! The owner's threads that start on a cheaper model (`docs/design/roles.md`
//! section 10, "Owner threads"): which post roots one, which runs are in
//! one, and the record of each move to the role's `model`.
//!
//! Holds: The store's side of the owner-thread models.
//!
//! Edit it for: What is kept of an owner thread or of its move. Which model
//! a run takes is in `activations/wake_model.rs`.

use rusqlite::{OptionalExtension, Row, params};
#[cfg(test)]
use serde_json::Value;
use serde_json::json;

use super::commitments::YARDD;
use super::{OWNER, PostKind, Store, StoreError};

/// The audit action of one move.
const THREAD_MOVED: &str = "thread_moved";

/// One move of a thread to the role's `model`: the `thread_moved` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ThreadMove {
    pub(crate) role: String,
    /// The thread's root post.
    pub(crate) root: i64,
    /// The run that moved it: the one that handed up or was sent what needs
    /// the normal model, else the first run that needed it.
    pub(crate) activation: i64,
    /// `asked`, `corrected`, `repeated_error`, `run_failed`, or `required`
    /// for work that needs the normal model whatever a run says.
    pub(crate) reason: String,
    pub(crate) from_model: String,
    pub(crate) to_model: String,
    pub(crate) at: i64,
}

impl Store {
    /// The root of the owner's thread that post `id` is in: none when the
    /// owner did not post the root, it is a ticket's non-comment thread or a stand-up's,
    /// or the post is in no thread.
    pub(crate) fn owner_thread_root(&self, id: i64) -> Result<Option<i64>, StoreError> {
        let post = self.post(id)?;
        // A decision is its own topic: the thread is the one it replies in,
        // as for any post in no topic that is no root. A root that replies
        // to the thread it continues is its own thread.
        let of = match (post.topic, post.reply_to) {
            (None, Some(replied)) if post.kind == PostKind::Decision || !self.is_root(&post)? => {
                replied
            }
            _ => post.id,
        };
        let root = match self.topic_root(of) {
            Ok(root) => root,
            Err(StoreError::NotInTopic(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let comment = match root.ticket {
            Some(ticket) => self.comment_thread(ticket)? == Some(root.id),
            None => false,
        };
        let covered = (root.ticket.is_none() || comment)
            && self.owners_own(&root)?
            && self.standup_of_topic(root.id)?.is_none();
        Ok(covered.then_some(root.id))
    }

    /// Whether post `id` is the owner's answer or decision.
    pub(crate) fn is_owner_ruling(&self, id: i64) -> Result<bool, StoreError> {
        let post = self.post(id)?;
        Ok(post.sender == OWNER && matches!(post.kind, PostKind::Answer | PostKind::Decision))
    }

    /// Record that run `id` is in the owner's thread of root `root`, with
    /// the role's `model` then, `normal`.
    pub(crate) fn set_owner_thread(
        &self,
        id: i64,
        root: i64,
        normal: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET owner_thread = ?2, owner_normal = ?3 WHERE id = ?1",
            params![id, root, normal],
        )?;
        Ok(())
    }

    /// The thread run `id` is in, under the owner-thread rules.
    pub(crate) fn owner_thread_of(&self, id: i64) -> Result<Option<i64>, StoreError> {
        Ok(self.conn.query_row(
            "SELECT owner_thread FROM activations WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Whether session `session` had a run, other than `id`, that was not
    /// under the owner-thread rules: it is from before the setting.
    pub(crate) fn session_predates_owner_threads(
        &self,
        session: i64,
        id: i64,
    ) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM activations WHERE session_id = ?1 AND id <> ?2
                              AND started_at IS NOT NULL AND owner_thread IS NULL)",
            [session, id],
            |row| row.get(0),
        )?)
    }

    /// Whether a run of `role` in the thread of `root` started on the
    /// normal model.
    pub(crate) fn thread_ran_normal(&self, role: &str, root: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM activations WHERE role = ?1 AND owner_thread = ?2
                              AND wake_model = 0 AND started_at IS NOT NULL)",
            params![role, root],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn thread_moved(&self, role: &str, root: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM thread_moves WHERE role = ?1 AND root = ?2)",
            params![role, root],
            |row| row.get(0),
        )?)
    }

    /// Record the move that run `id` made, for `reason`, when it was on a
    /// cheaper model in an owner's thread that had not moved.
    pub(in crate::store) fn record_run_move(
        &self,
        id: i64,
        reason: &str,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let moved = self.conn.execute(
                "INSERT OR IGNORE INTO thread_moves
                     (role, root, activation, reason, from_model, to_model, at)
                 SELECT role, owner_thread, id, ?2, model, owner_normal, ?3 FROM activations
                 WHERE id = ?1 AND owner_thread IS NOT NULL AND wake_model = 1",
                params![id, reason, self.now().0],
            )?;
            self.record_thread_moved(moved)
        })
    }

    /// Record the move that run `id` of `role` makes by starting on `normal`
    /// for work that needs it, when a run of the thread was on a cheaper
    /// model and it had not moved.
    pub(crate) fn record_required_move(
        &self,
        role: &str,
        root: i64,
        id: i64,
        normal: &str,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            let moved = self.conn.execute(
                "INSERT OR IGNORE INTO thread_moves
                     (role, root, activation, reason, from_model, to_model, at)
                 SELECT role, owner_thread, ?3, 'required', model, ?4, ?5 FROM activations
                 WHERE role = ?1 AND owner_thread = ?2 AND wake_model = 1 AND id <> ?3
                 ORDER BY id DESC LIMIT 1",
                params![role, root, id, normal, self.now().0],
            )?;
            self.record_thread_moved(moved)
        })
    }

    /// Run `id` has ended: put a move it made while running on the audit
    /// record, as `repeated_error` when that came first, at `repeated_at`.
    pub(in crate::store) fn record_move_of_ended_run(
        &self,
        id: i64,
        repeated_at: Option<i64>,
    ) -> Result<(), StoreError> {
        self.joined(|| {
            if let Some(at) = repeated_at {
                self.conn.execute(
                    "UPDATE thread_moves SET reason = 'repeated_error', at = ?2
                     WHERE activation = ?1 AND at > ?2",
                    params![id, at],
                )?;
            }
            let moved = self
                .conn
                .query_row(
                    "SELECT role, root, activation, reason, from_model, to_model, at
                     FROM thread_moves WHERE activation = ?1",
                    [id],
                    thread_move,
                )
                .optional()?;
            moved.map_or(Ok(()), |moved| self.audit_move(&moved))
        })
    }

    /// Put the move just inserted, when `inserted` is one, on the audit
    /// record, unless its run has yet to end: the end may show an earlier
    /// reason ([`Self::record_move_of_ended_run`]).
    fn record_thread_moved(&self, inserted: usize) -> Result<(), StoreError> {
        if inserted == 0 {
            return Ok(());
        }
        let moved = self.conn.query_row(
            "SELECT role, root, activation, reason, from_model, to_model, at
             FROM thread_moves ORDER BY seq DESC LIMIT 1",
            [],
            thread_move,
        )?;
        let ended: bool = self.conn.query_row(
            "SELECT state = 'ended' FROM activations WHERE id = ?1",
            [moved.activation],
            |row| row.get(0),
        )?;
        match ended {
            true => self.audit_move(&moved),
            false => Ok(()),
        }
    }

    /// Put `moved` on the audit record as `thread_moved`.
    fn audit_move(&self, moved: &ThreadMove) -> Result<(), StoreError> {
        let subject = json!({
            "role": moved.role,
            "root": moved.root,
            "activation": moved.activation,
            "reason": moved.reason,
            "from_model": moved.from_model,
            "to_model": moved.to_model,
            "at": moved.at,
        });
        self.record(YARDD, THREAD_MOVED, &subject)
    }

    /// What `role`'s runs on a cheaper model posted in the thread of `root`,
    /// each with its body, oldest first: none once a run on the normal model
    /// has started there, unless `taking_over`.
    pub(crate) fn earlier_thread_answers(
        &self,
        role: &str,
        root: i64,
        taking_over: bool,
    ) -> Result<Vec<(i64, String)>, StoreError> {
        let told = self.thread_ran_normal(role, root)?;
        if told && !taking_over {
            return Ok(Vec::new());
        }
        let mut statement = self.conn.prepare(
            "SELECT p.id, p.body FROM posts p JOIN activations a ON a.id = p.activation
             WHERE a.role = ?1 AND a.owner_thread = ?2 AND a.wake_model = 1
               AND (p.topic = ?2 OR p.reply_to = ?2)
               AND p.sender = ?1 AND p.kind NOT IN ('event', 'closed')
             ORDER BY p.id",
        )?;
        Ok(statement
            .query_map(params![role, root], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// Every move of a thread, oldest first.
    #[cfg(test)]
    pub(crate) fn thread_moves(&self) -> Result<Vec<ThreadMove>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT role, root, activation, reason, from_model, to_model, at
             FROM thread_moves ORDER BY seq",
        )?;
        Ok(statement
            .query_map([], thread_move)?
            .collect::<Result<_, _>>()?)
    }

    /// The `thread_moved` records on the audit record, oldest first.
    #[cfg(test)]
    pub(crate) fn thread_moved_records(&self) -> Result<Vec<Value>, StoreError> {
        self.audit_payloads(THREAD_MOVED)
    }

    /// Put `value` in `column` of post `id`: a shape that today's board
    /// writes no more, such as a question inside a thread.
    #[cfg(test)]
    pub(crate) fn rewrite_post(&self, id: i64, column: &str, value: &str) {
        let update = format!("UPDATE posts SET {column} = ?2 WHERE id = ?1");
        self.conn.execute(&update, params![id, value]).unwrap();
    }
}

fn thread_move(row: &Row<'_>) -> rusqlite::Result<ThreadMove> {
    Ok(ThreadMove {
        role: row.get(0)?,
        root: row.get(1)?,
        activation: row.get(2)?,
        reason: row.get(3)?,
        from_model: row.get(4)?,
        to_model: row.get(5)?,
        at: row.get(6)?,
    })
}
