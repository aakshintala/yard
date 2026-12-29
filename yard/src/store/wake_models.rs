//! What a role session's model is picked from (`docs/design/roles.md`,
//! section 10, "The model of a session"): the session's stored wake key,
//! whether an owner's words caused a run, what a post a wake is on asks of
//! its role, and what a run leaves to the normal model.
//!
//! Holds: The store's side of models by wake reason.
//!
//! Edit it for: What is kept or read to pick a session's model. The rules
//! that pick it are in `activations/wake_model.rs`.

use rusqlite::{OptionalExtension, params};

use super::lessons::{Subject, SubjectKind, Wake};
use super::posts::OWNER;
use super::{Activation, ActivationState, Post, PostKind, Store, StoreError};

impl Store {
    /// The wake key session `id` holds: `None` before its first run.
    pub(crate) fn session_wake_key(&self, id: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT wake_key FROM sessions WHERE id = ?1", [id], |row| {
                row.get::<_, Option<String>>(0)
            })
            .optional()?
            .flatten())
    }

    pub(crate) fn set_session_wake_key(&self, id: i64, key: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE sessions SET wake_key = ?2 WHERE id = ?1",
            params![id, key],
        )?;
        Ok(())
    }

    /// Whether `post` is the owner's own words: a post, reply, answer or
    /// decision of theirs, and no lane's.
    pub(crate) fn owners_own(&self, post: &Post) -> Result<bool, StoreError> {
        Ok(post.sender == OWNER
            && !matches!(post.kind, PostKind::Park | PostKind::Due | PostKind::Event)
            && !self.post_by_lane(post.id)?)
    }

    /// Run `queueing` for `post`: each activation it queues is caused by the
    /// owner when the post is the owner's own.
    pub(super) fn caused_by<T>(
        &self,
        post: &Post,
        queueing: impl FnOnce() -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let before = self
            .owner_wake
            .replace(self.owner_wake.get() || self.owners_own(post)?);
        let post_before = self.post_wake.replace(true);
        let out = queueing();
        self.post_wake.set(post_before);
        self.owner_wake.set(before);
        out
    }

    /// An owner's words caused activation `id`: this run when it is queued,
    /// the one that follows it when it runs already.
    pub(super) fn mark_owner_caused(&self, id: i64) -> Result<(), StoreError> {
        let column = match self.activation(id)?.state {
            ActivationState::Running => "owner_again",
            _ => "owner_caused",
        };
        self.conn.execute(
            &format!("UPDATE activations SET {column} = 1 WHERE id = ?1"),
            [id],
        )?;
        Ok(())
    }

    /// Carry to `next`, the run that follows `ended`, what the owner caused:
    /// what arrived while `ended` ran, and for a restart its own cause too.
    pub(super) fn carry_owner_cause(
        &self,
        ended: i64,
        next: i64,
        restart: bool,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET owner_caused =
                 (SELECT owner_again OR (?3 AND owner_caused) FROM activations WHERE id = ?1)
             WHERE id = ?2",
            params![ended, next, restart],
        )?;
        Ok(())
    }

    pub(crate) fn activation_owner_caused(&self, id: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT owner_caused FROM activations WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Whether post `id` is itself a second-review alert or reminder.
    pub(crate) fn post_is_second_review(&self, id: i64) -> Result<bool, StoreError> {
        Ok(is_second_review_card(&self.post(id)?))
    }

    /// Whether the post with `id` asks more of `role` than a cheap model is
    /// for: its thread holds a major decision `role` has yet to ratify, or
    /// is a second-review alert or its reminder.
    pub(crate) fn post_needs_normal_model(&self, id: i64, role: &str) -> Result<bool, StoreError> {
        let post = self.post(id)?;
        let root = match post.topic {
            Some(root) => self.post(root)?,
            None => post,
        };
        let second_review = is_second_review_card(&root) || is_second_review_card(&self.post(id)?);
        if second_review {
            return Ok(true);
        }
        Ok(self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM posts p
                  WHERE (p.id = ?1 OR p.topic = ?1) AND p.addressee = ?2
                    AND p.major = 1 AND {} AND NOT {})",
                super::major::unratified("p"),
                super::major::replaced("p")
            ),
            params![root.id, role],
            |row| row.get(0),
        )?)
    }

    /// Whether no session of `role` was given post `id`, or the run that
    /// had it did not take it.
    pub(crate) fn post_new_to_role(&self, role: &str, id: i64) -> Result<bool, StoreError> {
        Ok(!self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_posts p JOIN sessions s ON s.id = p.session
                           WHERE p.post = ?2 AND s.role = ?1 AND p.unread = 0)
                 OR (EXISTS(SELECT 1 FROM sends d JOIN activations a ON a.id = d.activation
                            WHERE d.item = 'P-' || ?2 AND a.role = ?1
                              AND (d.state = 'sent' OR (d.state = 'held'
                                   AND (a.end_reason IS NULL
                                        OR a.end_reason IN ('settled', 'waiting', 'unsettled')))))
                     AND NOT EXISTS(SELECT 1 FROM session_posts p
                                    JOIN sessions s ON s.id = p.session
                                    WHERE p.post = ?2 AND s.role = ?1 AND p.unread = 1))",
            params![role, id],
            |row| row.get::<_, bool>(0),
        )?)
    }

    /// Record that activation `id` starts on `model` after all, before its
    /// job is launched.
    pub(crate) fn set_activation_model(
        &self,
        id: i64,
        model: &str,
        family: &str,
        prompt_cache: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET model = ?2, family = ?3, prompt_cache = ?4 WHERE id = ?1",
            params![id, model, family, prompt_cache],
        )?;
        Ok(())
    }
}

/// The card's last detail line is its key.
fn is_second_review_card(post: &Post) -> bool {
    post.detail
        .as_deref()
        .and_then(|detail| detail.lines().last())
        .is_some_and(|line| {
            ["second-review ", "second-review-late "]
                .iter()
                .any(|key| line.starts_with(&super::cards::key_line(key)))
        })
}

/// What a run leaves to the normal model (D-1777-1 point 3, D-1777-2).
#[derive(Debug, Default)]
pub(crate) struct HandOver {
    /// The run is on a model its wake picked.
    pub(crate) wake_model: bool,
    /// Why it handed up, when it did.
    pub(crate) hand_up: Option<String>,
    /// A message that needs the normal model arrived while it ran.
    pub(crate) to_normal: bool,
    /// The run whose subject this one takes over.
    pub(crate) handed_from: Option<i64>,
    /// A message changed its owner thread's pick while it ran.
    pub(crate) repick: bool,
}

impl HandOver {
    /// Whether a run follows this one to take its subject over.
    pub(crate) fn moves(&self) -> bool {
        self.forces_normal() || self.repick
    }

    /// Whether that run is the normal model's.
    pub(crate) fn forces_normal(&self) -> bool {
        self.hand_up.is_some() || self.to_normal
    }
}

impl Store {
    pub(crate) fn hand_over(&self, id: i64) -> Result<HandOver, StoreError> {
        Ok(self.conn.query_row(
            "SELECT wake_model, hand_up, to_normal, handed_from, repick
             FROM activations WHERE id = ?1",
            [id],
            |row| {
                Ok(HandOver {
                    wake_model: row.get(0)?,
                    hand_up: row.get(1)?,
                    to_normal: row.get(2)?,
                    handed_from: row.get(3)?,
                    repick: row.get(4)?,
                })
            },
        )?)
    }

    /// The session of run `id`, when it has one, is on the normal model for
    /// good.
    pub(super) fn move_session_to_normal(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE sessions SET wake_key = 'normal'
             WHERE id = (SELECT session_id FROM activations WHERE id = ?1)",
            [id],
        )?;
        Ok(())
    }

    /// Record the model a starting run is on. One on the normal model is
    /// sent its messages as they are.
    pub(crate) fn set_on_wake_model(&self, id: i64, wake_model: bool) -> Result<(), StoreError> {
        self.joined(|| {
            self.conn.execute(
                "UPDATE activations SET wake_model = ?2, to_normal = to_normal AND ?2
                 WHERE id = ?1",
                params![id, wake_model],
            )?;
            if !wake_model {
                self.conn.execute(
                    "UPDATE sends SET hand_over = 0 WHERE activation = ?1 AND repick = 0",
                    [id],
                )?;
            }
            Ok(())
        })
    }

    /// Run `row` on a reminder or alert batch is over and the normal model
    /// takes what it left: a new batch of the members still open, at once,
    /// with none open too.
    pub(in crate::store) fn hand_over_batch(
        &self,
        row: &Activation,
        subject: Subject,
    ) -> Result<(), StoreError> {
        let Some(id) = subject.id else {
            return Ok(());
        };
        if subject.wake == Some(Wake::Sweep) {
            return self.hand_over_part(row, id);
        }
        // A batch no sweep made: its boundary is one no clock reaches.
        const SWEEP_AT: &str = "-600000 * (COALESCE(MAX(id), 0) + 1)";
        let next = if subject.kind == SubjectKind::Alerts {
            let open = self.current_alert_batch_members(id)?;
            self.end_alert_batch(id)?;
            let sweep_at: i64 = self.conn.query_row(
                &format!("SELECT {SWEEP_AT} FROM alert_batches"),
                [],
                |found| found.get(0),
            )?;
            let batch = self.create_alert_batch(&row.role, sweep_at, &open)?;
            Subject::of(SubjectKind::Alerts, Some(batch))
        } else if subject.wake == Some(Wake::Reminders) {
            let open = self.current_reminders(id)?;
            self.end_reminder_batch(id)?;
            let sweep_at: i64 = self.conn.query_row(
                &format!("SELECT {SWEEP_AT} FROM reminder_batches"),
                [],
                |found| found.get(0),
            )?;
            self.conn.execute(
                "INSERT INTO reminder_batches (role, sweep_at) VALUES (?1, ?2)",
                params![row.role, sweep_at],
            )?;
            let batch = self.conn.last_insert_rowid();
            for commitment in open {
                self.conn.execute(
                    "INSERT INTO reminder_batch_members (batch, commitment, waiting_since)
                     SELECT ?1, c.id, COALESCE(c.waiting_since, m.waiting_since)
                     FROM commitments c JOIN reminder_batch_members m
                       ON m.commitment = c.id AND m.batch = ?3
                     WHERE c.id = ?2",
                    params![batch, commitment.id, id],
                )?;
                self.conn.execute(
                    "UPDATE commitments SET waiting_since = NULL WHERE id = ?1",
                    [commitment.id],
                )?;
            }
            Subject {
                kind: SubjectKind::Due,
                id: Some(batch),
                wake: Some(Wake::Reminders),
            }
        } else {
            // One timed reminder's own run.
            subject
        };
        let next =
            self.insert_activation(&row.role, next, row.ticket, false, super::YARDD, None, None)?;
        self.set_handed_from(next, row.id)
    }

    pub(super) fn set_handed_from(&self, id: i64, from: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE activations SET handed_from = ?2 WHERE id = ?1",
            [id, from],
        )?;
        Ok(())
    }

    /// The messages that arrived during run `id` and are the normal model's,
    /// each the post it gives and its text as it was framed, oldest first.
    pub(crate) fn handed_messages(&self, id: i64) -> Result<Vec<(i64, String)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT CAST(substr(item, 3) AS INTEGER), text FROM sends
             WHERE activation = ?1 AND hand_over = 1 ORDER BY id",
        )?;
        Ok(statement
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }
}
